"""Build the static ARM64 release, its SPDX 2.3 inventory and checksums."""
import argparse
from datetime import datetime, timezone
import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import tomllib
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-unknown-linux-musl"
STEM = "naos-core-linux-arm64"
LICENSES = "usr/share/licenses/naos-core"
REPO = "https://github.com/mixtile-rockchip/naos-device-manager"
ALPINE_BRANCH = "3.24"
MUSL_VERSION = "1.2.6-r3"
MUSL_APK = f"musl-dev-{MUSL_VERSION}.apk"
MUSL_URL = f"https://dl-cdn.alpinelinux.org/alpine/v{ALPINE_BRANCH}/main/aarch64/{MUSL_APK}"
MUSL_APK_SHA256 = "45afe0a9f78de3402b6b5d11f5153ed955bf59d59b45344d9c3fed9f4bbf2f66"
MUSL_FILES = ("libc.a", "crt1.o", "Scrt1.o", "rcrt1.o", "crti.o", "crtn.o")
TARGET_LIB = Path("lib/rustlib") / TARGET / "lib"

# NVD vendor and target software for these crates. Each product name matches
# its crates.io name. The target software distinguishes names such as "http".
CARGO_CPE_VENDORS = {
    "axum-core": ("axum-core_project", "rust"),
    "bytes": ("tokio-rs", "rust"),
    "futures-task": ("rust-lang", "rust"),
    "generic-array": ("generic-array_project", "rust"),
    "http": ("hyper", "rust"),
    "hyper": ("hyper", "rust"),
    "idna": ("servo", "rust"),
    "mio": ("tokio", "rust"),
    "once_cell": ("once_cell_project", "*"),
    "rustls": ("rustls_project", "rust"),
    "sha2": ("sha2_project", "rust"),
    "smallvec": ("servo", "rust"),
    "socket2": ("rust-lang", "rust"),
    "tokio": ("tokio", "rust"),
    "tokio-rustls": ("tokio", "rust"),
    "untrusted": ("untrusted_project", "*"),
}


def output(*cmd):
    return subprocess.check_output(cmd, cwd=ROOT, text=True).strip()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def json_bytes(obj):
    return (json.dumps(obj, sort_keys=True, indent=2) + "\n").encode()


def checksum(algorithm, value):
    return {"algorithm": algorithm, "checksumValue": value}


def pkg(identifier, name, version, location, license_id="NOASSERTION"):
    record = {"SPDXID": identifier, "name": name,
            "downloadLocation": location, "filesAnalyzed": False, "licenseDeclared": license_id,
            "licenseConcluded": "NOASSERTION", "copyrightText": "NOASSERTION"}
    if version:
        record["versionInfo"] = version
    return record


def add_cpe(record, vendor, product, target_sw="*", *, upstream_version=None):
    version = upstream_version or record.get("versionInfo", "")
    if version == "NOASSERTION" or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._+-]*", version):
        return
    cpe_version = version.replace("+", r"\+")
    record.setdefault("externalRefs", []).append({
        "referenceCategory": "SECURITY", "referenceType": "cpe23Type",
        "referenceLocator": f"cpe:2.3:a:{vendor}:{product}:{cpe_version}:*:*:*:*:{target_sw}:*:*",
    })


def relation(source, kind, target):
    return {"spdxElementId": source, "relationshipType": kind, "relatedSpdxElement": target}


def prepare_musl(sysroot, overlay, apk_path):
    if apk_path is None:
        with urlopen(MUSL_URL, timeout=60) as response:
            data = response.read()
    else:
        data = apk_path.read_bytes()
    if sha(data) != MUSL_APK_SHA256:
        raise ValueError(f"SHA256 mismatch for {MUSL_APK}")

    # rust-lld takes both libc.a and the startup objects from the target
    # sysroot. Share the installed Rust libraries and replace the musl files
    # together in a private directory for this link.
    lib = overlay / TARGET_LIB
    native = lib / "self-contained"
    native.mkdir(parents=True)
    for entry in (sysroot / TARGET_LIB).iterdir():
        if entry.name != "self-contained":
            (lib / entry.name).symlink_to(entry)
    for entry in (sysroot / TARGET_LIB / "self-contained").iterdir():
        if entry.name not in MUSL_FILES:
            (native / entry.name).symlink_to(entry)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz", ignore_zeros=True) as apk:
        for name in MUSL_FILES:
            (native / name).write_bytes(apk.extractfile("usr/lib/" + name).read())
    return native


def build(sysroot, apk_path):
    with tempfile.TemporaryDirectory(prefix="naos-core-musl-") as directory:
        overlay = Path(directory)
        native = prepare_musl(sysroot, overlay, apk_path)
        link_map = overlay / "naos-core.map"
        cmd = ["cargo", "rustc", "--locked", "--release", "--bin", "naos-core", "--target", TARGET,
               "--message-format=json-render-diagnostics", "--", "--sysroot", str(overlay),
               "-C", "linker=rust-lld", "-C", f"link-arg=-Map={link_map}"]
        events = [json.loads(line) for line in output(*cmd).splitlines()]
        libc = native / "libc.a"
        if f"{libc}(" not in link_map.read_text():
            raise ValueError("The ARM64 link map contains no objects from the pinned Alpine libc.a")
        libc_hash = sha(libc.read_bytes())
    artifacts = [e for e in events if e["reason"] == "compiler-artifact"]
    binary, = [Path(a["executable"]) for a in artifacts if a.get("executable") and a["target"]["name"] == "naos-core"]
    headers = output("readelf", "-hldW", binary)
    if not re.search(r"Machine:\s+AArch64", headers) or "INTERP" in headers or "(NEEDED)" in headers:
        raise ValueError("Expected a static ARM64 executable")
    crates = set()
    for a in artifacts:
        manifest = Path(a["manifest_path"])
        if manifest == ROOT / "Cargo.toml":
            continue
        if any(Path(f).suffix == ".rlib" and Path(f).is_relative_to(binary.parent) for f in a["filenames"]):
            if not a["package_id"].startswith("registry+"):
                raise ValueError(f"Release dependency has no registry checksum: {manifest.parent.name}")
            crates.add(manifest)
    if not crates:
        raise ValueError("Cargo reported no target libraries")
    return binary, crates, libc_hash


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--output", type=Path, default=ROOT / "target/dist")
    parser.add_argument("--musl-apk", type=Path, help=f"use a local copy of {MUSL_APK}")
    args = parser.parse_args()
    sysroot = Path(output("rustc", "--print", "sysroot"))
    binary, manifests, libc_hash = build(sysroot, args.musl_apk)
    revision = output("git", "rev-parse", "HEAD")
    epoch = int(output("git", "show", "-s", "--format=%ct", "HEAD"))
    rust = output("rustc", "--version")
    lock = (ROOT / "Cargo.lock").read_bytes()
    locked = {(p["name"], p["version"]): p["checksum"] for p in tomllib.loads(lock.decode())["package"] if "checksum" in p}
    exe = "usr/bin/naos-core"
    payload = {exe: (binary.read_bytes(), 0o755)}
    for src, dest, mode in (("config/device.ini.example", "etc/naos-core/device.ini", 0o600),
                            ("config/naosd.yml", "etc/naosd/config.yml", 0o644),
                            ("init.d/naos-core", "etc/init.d/naos-core", 0o755),
                            ("init.d/naosd", "etc/init.d/naosd", 0o755)):
        payload[dest] = ((ROOT / src).read_bytes(), mode)
    app = "SPDXRef-Core"
    primary = pkg(app, "naos-core", args.version, REPO + "/tree/" + revision)
    primary.update(packageFileName=exe, checksums=[checksum("SHA256", sha(payload[exe][0]))])
    packages = [primary]
    relations = [relation("SPDXRef-DOCUMENT", "DESCRIBES", app)]
    for manifest in sorted(manifests, key=lambda p: p.parent.name):
        crate = tomllib.loads(manifest.read_text())["package"]
        name, version = crate["name"], crate["version"]
        archive_hash = locked[name, version]
        identifier = "SPDXRef-Crate-" + archive_hash
        record = pkg(identifier, name, version, f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
                     crate.get("license", "NOASSERTION").replace("/", " OR "))
        record["checksums"] = [checksum("SHA256", archive_hash)]
        record["externalRefs"] = [{"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl",
                                   "referenceLocator": f"pkg:cargo/{name}@{version}"}]
        if name in CARGO_CPE_VENDORS:
            vendor, target_sw = CARGO_CPE_VENDORS[name]
            add_cpe(record, vendor, name, target_sw)
        packages.append(record)
        relations.append(relation(app, "STATIC_LINK", identifier))
        directory = manifest.parent
        notices = {f for f in directory.iterdir() if f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))}
        if crate.get("license-file"):
            notices.add(directory / crate["license-file"])
        for notice in sorted(notices):
            for f in sorted(notice.rglob("*") if notice.is_dir() else [notice]):
                if f.is_file() and f.resolve().is_relative_to(directory.resolve()):
                    payload[f"{LICENSES}/{name}-{version}/{f.relative_to(directory)}"] = (f.read_bytes(), 0o644)
    rust_version = rust.split()[1]
    std = pkg("SPDXRef-RustStd", "Rust standard library", rust_version,
              f"https://static.rust-lang.org/dist/rust-std-{rust_version}-{TARGET}.tar.xz")
    packages.append(std)
    relations.append(relation(app, "STATIC_LINK", std["SPDXID"]))
    docs = sysroot / "share/doc/rust"
    payload[f"{LICENSES}/rust/COPYRIGHT-library.html"] = ((docs / "COPYRIGHT-library.html").read_bytes(), 0o644)
    for f in sorted((docs / "licenses").glob("*.txt")):
        payload[f"{LICENSES}/rust/{f.name}"] = (f.read_bytes(), 0o644)
    musl = pkg("SPDXRef-libc", "musl-dev", MUSL_VERSION, MUSL_URL, "MIT")
    musl["packageFileName"] = MUSL_APK
    musl["checksums"] = [checksum("SHA256", MUSL_APK_SHA256)]
    musl["sourceInfo"] = f"Alpine aarch64 static libc.a (SHA256 {libc_hash}) and musl startup objects"
    musl["externalRefs"] = [{"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl",
                             "referenceLocator": f"pkg:apk/alpine/musl-dev@{MUSL_VERSION}"
                                                 f"?arch=aarch64&distro=alpine-{ALPINE_BRANCH}&upstream=musl"}]
    add_cpe(musl, "musl-libc", "musl", upstream_version=MUSL_VERSION.split("-r")[0])
    packages.append(musl)
    relations.append(relation(app, "STATIC_LINK", musl["SPDXID"]))
    payload[f"{LICENSES}/musl/COPYRIGHT"] = ((ROOT / "licenses/musl-COPYRIGHT").read_bytes(), 0o644)

    unwind = pkg("SPDXRef-libunwind", "LLVM libunwind", None, std["downloadLocation"])
    unwind["packageFileName"] = "libunwind.a"
    unwind["sourceInfo"] = f"libunwind.a from the Rust {rust_version} {TARGET} standard library distribution"
    unwind["checksums"] = [checksum("SHA256", sha((sysroot / TARGET_LIB / "self-contained/libunwind.a").read_bytes()))]
    packages.append(unwind)
    relations.append(relation(app, "STATIC_LINK", unwind["SPDXID"]))
    info = {"schema_version": 2, "version": args.version, "source_revision": revision, "target": TARGET,
            "rustc": rust, "cargo_lock_sha256": sha(lock), "binary_sha256": sha(payload[exe][0])}
    payload["build-info.json"] = (json_bytes(info), 0o644)
    files = []
    for path, (data, _) in sorted(payload.items()):
        identifier = "SPDXRef-File-" + sha(path.encode())
        files.append({"SPDXID": identifier, "fileName": path, "checksums": [
                          checksum("SHA1", hashlib.sha1(data).hexdigest()), checksum("SHA256", sha(data))],
                      "licenseConcluded": "NOASSERTION", "copyrightText": "NOASSERTION"})
        relations.append(relation(app, "CONTAINS", identifier))
    file_hashes = sorted(f["checksums"][0]["checksumValue"] for f in files)
    primary.update(filesAnalyzed=True, licenseInfoFromFiles=["NOASSERTION"],
                   packageVerificationCode={"packageVerificationCodeValue": hashlib.sha1("".join(file_hashes).encode()).hexdigest(),
                                            "packageVerificationCodeExcludedFiles": ["sbom.spdx.json"]})
    document = {"spdxVersion": "SPDX-2.3", "dataLicense": "CC0-1.0", "SPDXID": "SPDXRef-DOCUMENT",
                "name": STEM + "-" + args.version, "creationInfo": {"creators": ["Organization: NAOS"],
                "created": datetime.fromtimestamp(epoch, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")},
                "comment": "Cargo library inputs come from this release build for the ARM64 target. "
                           "Link-time optimization may remove unused code.",
                "packages": packages, "relationships": relations, "files": files}
    document["documentNamespace"] = "https://spdx.org/spdxdocs/naos-core-" + sha(json_bytes(document))
    sbom = json_bytes(document)
    payload["sbom.spdx.json"] = (sbom, 0o644)
    args.output.mkdir(parents=True, exist_ok=True)
    archive = args.output / (STEM + ".tar.gz")
    with archive.open("wb") as raw, gzip.GzipFile(fileobj=raw, filename="", mode="wb", mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w|", format=tarfile.GNU_FORMAT) as tar:
            for path, (data, mode) in sorted(payload.items()):
                entry = tarfile.TarInfo(path)
                entry.size, entry.mode, entry.mtime = len(data), mode, epoch
                tar.addfile(entry, io.BytesIO(data))
    sidecar = args.output / (STEM + ".spdx.json")
    sidecar.write_bytes(sbom)
    (args.output / "SHA256SUMS").write_text("".join(f"{sha(p.read_bytes())}  {p.name}\n" for p in (archive, sidecar)))
    print(f"{archive} ({len(manifests)} target crates, {len(files)} payload files)")


if __name__ == "__main__":
    main()
