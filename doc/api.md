# NAOS Core HTTP API

**English** | [简体中文](api.zh-CN.md)

## Connect to the device

Run the examples on the NAOS device. When `[http] enabled=true` in `/etc/naos-core/device.ini`, the default address is `127.0.0.1:8890`. The same routes are available over the Unix socket `/run/naos/core.sock` (mode `0600`), including when TCP is disabled.

```sh
api=http://127.0.0.1:8890
curl -sS "$api/healthz"
sudo curl -sS --unix-socket /run/naos/core.sock http://localhost/healthz
```

For requests with a JSON body, send `Content-Type: application/json` and one object of up to 4096 bytes. Use only the fields defined for the endpoint. Control requests with a nonempty `Origin` or with `Sec-Fetch-Site: cross-site` return `403 CROSS_ORIGIN`.

Successful reads return HTTP `200`. For an API error, use the HTTP status and `error.code` in your application. For example, submitting a relative update path returns HTTP `400` with this body.

```json
{"error":{"code":"INVALID_PATH","message":"path must be an absolute local file path"}}
```

## Device information

| Request | Example HTTP `200` response | Meaning |
| --- | --- | --- |
| `GET /healthz` | `{"status":"ok"}` | Core is responding. |
| `GET /v1/system` | `{"version":"0.0.7","build_id":"20261126T04Z","machine":"mixtile-vision1-v3"}` | The running firmware version, build ID and machine. Missing build or machine values are empty strings. |
| `GET /v1/oem` | `{"sn":"0123456789abcdef","mac":"02:00:00:00:00:01"}` | Device serial number and OEM MAC address. |

On RK3588, Core reads the programmed OEM serial first and falls back to the CPU serial. On RK3568 it reads the CPU serial and returns an empty `mac`. If neither serial is available on a supported device, `sn` is `XXXXXXXXXXXXXXXX`. An unsupported SoC returns `501 OEM_UNSUPPORTED`. If Core cannot read valid firmware metadata, `/v1/system` returns `503 SYSTEM_INFO_UNAVAILABLE`.

```sh
curl -sS "$api/v1/oem"
curl -sS "$api/v1/system"
```

## Firmware updates

### Submit a local RAUC bundle

`POST /v1/update` takes the absolute path of a regular `.raucb` file already on the device. Copy the bundle to the device before submitting the request. Use a persistent location such as `/userdata/update.raucb`.

```sh
curl -sS -i -X POST "$api/v1/update" \
  -H 'Content-Type: application/json' \
  -d '{"path":"/userdata/update.raucb","request_id":"release-0.0.7"}'
```

HTTP `202` returns the task ID. Save it to follow the installation across a reboot.

```json
{"status":"accepted","path":"/userdata/update.raucb","task_id":"b4f33757-b32a-4440-8244-dba183b2da60","state":"installing"}
```

`path` is required. The optional `request_id` accepts 1–128 ASCII letters, digits or punctuation (`.`, `_`, `:`, `-`). While a task is retained, retrying the same ID and path returns that task. Reusing its ID for a different path returns `409 REQUEST_CONFLICT`. A missing file returns `404 INVALID_PATH`. A relative path, a directory or a final path component that is a symlink returns `400 INVALID_PATH`. An update already in progress can return `409 UPDATE_BUSY`.

### Follow progress and confirm the new boot

```sh
task_id=b4f33757-b32a-4440-8244-dba183b2da60
curl -sS "$api/v1/update-tasks/$task_id"
```

| Request | HTTP `200` response |
| --- | --- |
| `GET /v1/update-tasks/{id}` | The persisted task object. Common fields are `id`, `source` (`local` or `hawkbit`), `state`, `created_at`, `updated_at`, `progress`, `result` and `target_bootname`. A task can also include `request_id`, `path`, `version` and `error`. An unknown ID returns `404 TASK_NOT_FOUND`. |
| `GET /v1/update-tasks` | `{"tasks":[]}` when empty. Each entry has the same structure as the single-task response. |
| `GET /v1/update` | A snapshot of the current RAUC operation, for example `{"operation":"idle","progress":{"percentage":0,"message":"","depth":0},"last_error":"","pending":false,"result":null}`. `path` is included when available. |

These fields from a single-task response show an installation in progress.

```json
{
  "id": "b4f33757-b32a-4440-8244-dba183b2da60",
  "source": "local",
  "state": "installing",
  "target_bootname": "B",
  "progress": {"percentage":42,"message":"Copying image","depth":2},
  "result": null
}
```

A local task normally moves from `submitted` to `installing`. `running_external` identifies a task being handled by the external updater. `result` is `null` until an installation result is known, `0` on success, and nonzero on failure.

When the task reaches `installed_pending_reboot`, Core requests a reboot once it verifies the installation and slot state. For a system update, query the same task after the device returns. `boot_confirmed` indicates the new system boot was confirmed. For `failed` or `unknown`, inspect `error` and the saved task details.

## Containers

`GET /v1/containers` lists containers known to `naosd`. The response is `{"containers":[]}` when empty. Each entry contains `id`, `pid`, `running`, `status`, `bundle`, `rootfs`, `created`, `owner`, `cgroup_path` and `process_start_time`.

`POST /v1/containers/{id}/{action}` operates on a container by ID. The supported actions are `start`, `stop` and `restart`. An ID starts with an ASCII letter or digit and is at most 128 characters long. The remaining characters can also include periods, underscores and hyphens.

```sh
curl -sS "$api/v1/containers"
curl -sS -X POST "$api/v1/containers/app1/start"
```

A successful start returns `200` and `{"status":"ok","id":"app1","action":"start"}`. Common errors are `404 CONTAINER_NOT_FOUND`, `409 CONTAINER_STATE_CONFLICT` and `503 CONTAINERS_UNAVAILABLE`.

## mDNS service announcements

Use `PUT /v1/mdns/services/{id}` to create or update an Avahi service declaration. Supply `name` (1–63 UTF-8 bytes), `type` (`_service._tcp` or `_service._udp`) and `port` (1–65535). Optional `txt` maps strings to strings. The service ID follows the same character rules as a container ID and is at most 64 characters long.

Set `host` to the hostname clients should connect to. A short name such as `camera` becomes `camera.local`. A fully qualified name such as `camera.lab.example` is preserved, with any final dot removed. Choose a name that resolves to the service address. To use the device’s current `.local` hostname, omit `host` or send `"host":""`. This also resets a previously customized target when updating the same service ID.

```sh
curl -sS -X PUT "$api/v1/mdns/services/web" \
  -H 'Content-Type: application/json' \
  -d '{"name":"Device web interface","type":"_http._tcp","port":8080,"host":"camera","txt":{"path":"/"}}'
```

HTTP `200` returns the saved declaration. `configured` means Core has saved the configuration for Avahi to publish.

```json
{"id":"web","name":"Device web interface","type":"_http._tcp","port":8080,"host":"camera.local","txt":{"path":"/"},"state":"configured"}
```

| Request | Response |
| --- | --- |
| `GET /v1/mdns/services` | `200` with `{"services":[]}` or a list of saved declarations under `services`. |
| `DELETE /v1/mdns/services/{id}` | `204` with an empty body. An unknown ID returns `404 MDNS_NOT_FOUND`. |

Core accepts up to 32 declarations. Invalid service details return `400 INVALID_MDNS_SERVICE`. Reaching the limit returns `409 MDNS_CONFLICT`. Failure to access Avahi’s service configuration returns `503 MDNS_UNAVAILABLE`.

## hawkBit OTA

`GET /v1/hawkbit` returns HTTP `200` with the local OTA client status. For example, a device with OTA disabled returns this snapshot.

```json
{
  "enabled": false,
  "state": "disabled",
  "heartbeat": {"last_success":"0001-01-01T00:00:00Z","next_poll":"0001-01-01T00:00:00Z","http_status":0},
  "updater": {"phase":"disabled","started_at":"0001-01-01T00:00:00Z","completed_at":"0001-01-01T00:00:00Z","next_run":"0001-01-01T00:00:00Z","exit_code":null,"download_percent":null},
  "recent_logs": []
}
```

During an update, `heartbeat` describes contact with the server. `updater` reports the phase and, when available, the task ID, exit code and download percentage. Use the task ID to read the installation result.

`POST /v1/hawkbit/reload` applies a saved registration over the Unix socket. The `naos-core hawkbit register` command calls it automatically. `config_path` must be the absolute path of the configuration used by the running Core service.

```sh
sudo curl -sS -i --unix-socket /run/naos/core.sock \
  -X POST http://localhost/v1/hawkbit/reload -H 'Content-Type: application/json' \
  -d '{"config_path":"/etc/naos-core/device.ini"}'
```

HTTP `200` with `{"applied":true,"pending":false}` means the settings are active. HTTP `202` with `{"applied":false,"pending":true}` means they will apply after the active update cycle. Calling this endpoint over TCP returns `403 UNIX_REQUIRED`. A configuration that Core cannot apply returns `503 APPLY_FAILED`.

## Reboot and factory reset

Each request takes an empty body and returns HTTP `202` with `{"status":"accepted"}`. Choose the operation that matches the intended effect.

| Request | Effect |
| --- | --- |
| `POST /v1/reboot` | Requests a normal device reboot. |
| `POST /v1/recovery` | Records a factory reset and requests a reboot. **The next boot clears all persistent data on `userdata`**, including writable configuration and application data. |

An active installation can return `409 UPDATE_BUSY`. A restart already requested through these endpoints returns `409 REBOOT_PENDING`.
