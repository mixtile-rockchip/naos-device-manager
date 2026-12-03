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

### Reading a response

| HTTP status | What it tells you |
| --- | --- |
| `200 OK` | Read the returned resource or the acknowledgement of a completed request. A successful query can return an upgrade task whose own `state` is `failed`. |
| `202 Accepted` | Core accepted the request. For a firmware update, save the returned task ID and follow its `state` across the reboot. |
| `204 No Content` | The mDNS declaration was deleted. The response body is empty. |
| `4xx` / `5xx` | For errors reported by Core, use `error.code` to decide how to handle the failure and `error.message` for a human-readable explanation. |

Submitting a relative bundle path, for example, returns HTTP `400`.

```json
{"error":{"code":"INVALID_PATH","message":"path must be an absolute local file path"}}
```

## Device information

| Request | Example HTTP `200` response |
| --- | --- |
| `GET /healthz` | `{"status":"ok"}` |
| `GET /v1/system` | `{"version":"0.0.7","build_id":"20261126T04Z","machine":"mixtile-vision1-v3"}` |
| `GET /v1/oem` | `{"sn":"0123456789abcdef","mac":"02:00:00:00:00:01"}` |

| Field | Type | Meaning |
| --- | --- | --- |
| `status` | string | `ok` from `/healthz` means Core responded to the health check. |
| `version` | string | Version of the firmware currently running on the device. |
| `build_id`, `machine` | strings | Build identifier and board identifier recorded in the firmware. An unavailable value is `""`. |
| `sn` | string | On RK3588, the programmed OEM serial takes priority over the CPU serial. RK3568 uses the CPU serial. The fallback when no serial is available is `XXXXXXXXXXXXXXXX` (16 Xs). |
| `mac` | string | OEM MAC address. An unreadable address is `""`. RK3568 returns `""`. |

An unsupported SoC returns `501 OEM_UNSUPPORTED` from `/v1/oem`. If Core cannot read valid firmware metadata, `/v1/system` returns `503 SYSTEM_INFO_UNAVAILABLE`.

```sh
curl -sS "$api/v1/oem"
curl -sS "$api/v1/system"
```

## Firmware updates

### Submit a local RAUC bundle

`POST /v1/update` takes the absolute path of a regular `.raucb` file already on the device. Copy the bundle to the device before submitting the request. Use a persistent location such as `/userdata/update.raucb`. To install now and reboot later, set `reboot` to `false`.

```sh
curl -sS -i -X POST "$api/v1/update" \
  -H 'Content-Type: application/json' \
  -d '{"path":"/userdata/update.raucb","request_id":"release-0.0.7","reboot":false}'
```

HTTP `202` returns the task ID. Save it to follow the installation across a reboot.

```json
{"status":"accepted","path":"/userdata/update.raucb","task_id":"b4f33757-b32a-4440-8244-dba183b2da60","state":"installing"}
```

| Field | Where it appears | Meaning |
| --- | --- | --- |
| `path` | Request and response | Required absolute path to the local bundle. The response identifies the file associated with the task. |
| `reboot` | Optional request field | JSON boolean. Defaults to `true`, which requests an automatic reboot after installation once Core's checks pass. With `false`, the caller chooses when to reboot. |
| `request_id` | Optional request field | Caller-chosen retry key (1–128 ASCII letters, digits, periods, underscores, colons or hyphens). A retry with the same key and path retrieves the stored task and keeps its original reboot setting, even if the retry changes or omits `reboot`. |
| `task_id` | Response | Core-generated task ID. The same value appears as `id` in the task detail and list endpoints. |
| `status` | Response | `accepted` acknowledges submission. A retry of the same key and path still returns `202` and `accepted`, even if the task has already finished. |
| `state` | Response | Current state of the new or existing task. The values are listed below. |

Reusing the same request ID for a different path returns `409 REQUEST_CONFLICT`. A missing file returns `404 INVALID_PATH`. A relative path, a directory or a final path component that is a symlink returns `400 INVALID_PATH`. An update already in progress can return `409 UPDATE_BUSY`.

When RAUC finishes installing the local bundle and the task reaches `installed_pending_reboot`, Core deletes the submitted `.raucb` for both `reboot` settings. Core also deletes the bundle if signature or manifest validation fails or installation definitively fails. It keeps the bundle while installation is in progress, when RAUC is busy or temporarily unavailable, or while the installation outcome is unknown. If another file replaces the submitted bundle at the same path, Core leaves the replacement in place.

### Follow progress and confirm the new boot

```sh
task_id=b4f33757-b32a-4440-8244-dba183b2da60
curl -sS "$api/v1/update-tasks/$task_id"
```

If you submitted `"reboot":false`, the device continues running the current system after installation. Once the task reaches `installed_pending_reboot`, call `POST /v1/reboot` when you are ready to switch to the installed system.

```sh
curl -sS -i -X POST "$api/v1/reboot"
```

| Request | HTTP `200` response |
| --- | --- |
| `GET /v1/update-tasks/{id}` | A persisted task, including its installation and boot state. An unknown ID returns `404 TASK_NOT_FOUND`. |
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

#### Task state and installation result

**To check whether a system upgrade succeeded, query the same task after reboot and compare the JSON string `state` to `"boot_confirmed"`.** `result` is an integer or `null` and records the RAUC installation completion code.

Applications and scripts call the device's `/v1/*` endpoints. For hawkBit OTA, the device initiates requests to `/{tenant}/controller/v1/{device}` on the platform, which does not call back into the device API.

| Task `state` | Meaning |
| --- | --- |
| `submitted` | Core recorded the request. RAUC acceptance may still be pending. |
| `installing` | Core is tracking a local installation. Read `progress` for the latest step. |
| `running_external` | Core is tracking a run of the external updater. |
| `installed_pending_reboot` | Installation in the target slot is complete and Core cleans up the submitted local bundle. The system upgrade awaits boot confirmation. Query the same task when the device returns. |
| `boot_confirmed` | Core confirmed the expected boot outcome. For a system update, the new system is running and has passed its boot check. |
| `failed` | Core recorded a failure, for example an installation error or a rollback. Read the task's `error` string. |
| `unknown` | Core has insufficient evidence to establish the outcome. Read `error` for the reason. |

| `result` value | Meaning |
| --- | --- |
| `null` | Core has no matching RAUC completion code. This can occur while idle, during installation or when the completion signal was missed. |
| `0` | RAUC reported installation success. A later boot can still fail. |
| Nonzero integer | RAUC reported installation failure. |

For example, if installation succeeds and the device then rolls back to the previous slot, the task can contain **`"result": 0` and `"state": "failed"`**. In that case the task's `error` describes the rollback.

#### Task fields

| Field | Meaning |
| --- | --- |
| `id`, `request_id` | Core's task ID and, when available, the request's retry key. Use `id` in the task URL. |
| `source`, `action_id` | `local` for a local submission or `hawkbit` for the OTA updater. `action_id` identifies the OTA action when available. |
| `created_at`, `updated_at` | UTC timestamps for task creation and the last recorded update. |
| `path`, `version` | Local bundle path and the bundle's firmware version, when available. |
| `target_slot`, `target_bootname` | For a system update, the RAUC target slot and its boot label, for example `rootfs.1` and `B`. |
| `progress.percentage`, `progress.message`, `progress.depth` | RAUC's reported progress percentage, current step description and nesting depth. Use `state` to confirm completion. |
| `error` | Diagnostic **string** included when a task has a recorded error or its outcome is uncertain. A query for that task can still return HTTP `200`. |
| `updater_exit` | Exit code of the external updater process, when recorded. RAUC reports its own installation code in `result`. |

<details>
<summary>Additional diagnostic fields</summary>

| Field | Meaning |
| --- | --- |
| `manifest_hash`, `images` | Hash of the bundle manifest and a map of image checksums by slot class. |
| `boot_id`, `boot_slot`, `primary` | Linux boot ID at task creation, the observed booted slot and the RAUC primary slot. |
| `before`, `installed` | RAUC slot records captured before the update and for the slots identified as installed. These can include versions, checksums and installation transactions. |
| `external_identity` | Identity of the tracked external updater, including its PID, start time, boot ID and configuration file information. |
| `observed_installing` | Included as `true` when Core observed RAUC performing an operation. |

</details>

#### Current RAUC snapshot

`GET /v1/update` describes the installer at the time of the query. To look up a particular upgrade after a reboot, query its task ID.

| Field | Meaning |
| --- | --- |
| `operation`, `progress` | RAUC's current operation, such as `idle`, and the same percentage, message and depth fields shown above. |
| `pending` | `true` while Core awaits a RAUC completion signal for an operation it is tracking. |
| `result`, `last_error` | Observed RAUC completion code, with the values described above, and RAUC's latest error text (`""` when empty). |
| `path` | Bundle path associated with the tracked operation, when available. |

## Containers

`GET /v1/containers` lists containers known to `naosd`. The response is `{"containers":[]}` when empty.

| Field in each container | Meaning |
| --- | --- |
| `id` | Container identifier to use in the control URL. |
| `running`, `status` | Boolean running flag and runtime status text, such as `running` or `stopped`. |
| `pid`, `process_start_time` | Host PID of the container process and its numeric Linux start time. The runtime uses the pair to distinguish processes when a PID is reused. |
| `bundle`, `rootfs`, `cgroup_path` | Paths recorded by the runtime for the OCI bundle, root filesystem and control group. |
| `created`, `owner` | Creation timestamp and owner recorded by the runtime. |

`POST /v1/containers/{id}/{action}` operates on a container by ID. The supported actions are `start`, `stop` and `restart`. An ID starts with an ASCII letter or digit and is at most 128 characters long. The remaining characters can also include periods, underscores and hyphens.

```sh
curl -sS "$api/v1/containers"
curl -sS -X POST "$api/v1/containers/app1/start"
```

A successful start returns `200` and `{"status":"ok","id":"app1","action":"start"}`. Common errors are `404 CONTAINER_NOT_FOUND`, `409 CONTAINER_STATE_CONFLICT` and `503 CONTAINERS_UNAVAILABLE`.

## mDNS service announcements

Use `PUT /v1/mdns/services/{id}` to create or update an Avahi service declaration.

| Field | Where it appears | Meaning |
| --- | --- | --- |
| `id` | URL and response | Stable identifier for updating or deleting the declaration. It follows the same character rules as a container ID and is at most 64 characters long. |
| `name` | Required | Service instance name displayed to clients, 1–63 UTF-8 bytes. |
| `type`, `port` | Required | Service type (`_service._tcp` or `_service._udp`) and connection port (1–65535). |
| `host` | Optional in request | Hostname clients should connect to. `camera` becomes `camera.local`. A qualified name such as `camera.lab.example` keeps its suffix, with any final dot removed. Choose a name that resolves to the service address. |
| `txt` | Optional | DNS-SD TXT metadata as string keys and string values, for example `{"path":"/"}`. Omitted from the response when empty. |
| `state` | Response | `configured` means Core saved the declaration for Avahi to publish. |

Omitting `host` or sending `"host":""` sets the target to the device’s current `.local` hostname. Use the same service ID to reset a previously customized target this way.

```sh
curl -sS -X PUT "$api/v1/mdns/services/web" \
  -H 'Content-Type: application/json' \
  -d '{"name":"Device web interface","type":"_http._tcp","port":8080,"host":"camera","txt":{"path":"/"}}'
```

HTTP `200` returns the saved declaration.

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

| Field | Meaning |
| --- | --- |
| `enabled`, `state` | Whether OTA is enabled and the local client's lifecycle state, such as `disabled` or `running`. |
| `heartbeat.last_success`, `heartbeat.next_poll` | UTC time of the last successful poll and the scheduled next poll. |
| `heartbeat.http_status` | HTTP code from the last heartbeat attempt. `0` means no HTTP status was obtained. |
| `heartbeat.polling_sleep`, `heartbeat.action`, `heartbeat.error` | Poll interval returned by the server, advertised action (`deployment` or `cancel`), and heartbeat error text, when available. |
| `updater.phase`, `updater.task_id`, `updater.pid` | Phase of the external updater run and its task and process IDs when recorded. Look up the task ID in `GET /v1/update-tasks/{id}` to check the upgrade outcome. |
| `updater.started_at`, `updater.completed_at`, `updater.next_run` | UTC times for the start and end of the updater run and the next scheduled run. |
| `updater.exit_code`, `updater.error` | Process exit code (`null` until recorded) and optional diagnostic text. A successful process exit has code `0`. |
| `updater.download_percent` | The current implementation returns `null` for download progress. RAUC installation progress is available in the task's `progress` object. |
| `system_version`, `attributes_error` | System version collected for reporting to hawkBit and any error collecting or reporting device attributes. Empty values are omitted. |
| `recent_logs` | Array of recent updater log lines. An empty array means there are no lines to display. |

An unavailable heartbeat or updater timestamp appears as `0001-01-01T00:00:00Z`. This value means no time has been recorded or scheduled for that field.

`POST /v1/hawkbit/reload` applies a saved registration over the Unix socket. The `naos-core hawkbit register` command calls it automatically. `config_path` must be the absolute path of the configuration used by the running Core service.

```sh
sudo curl -sS -i --unix-socket /run/naos/core.sock \
  -X POST http://localhost/v1/hawkbit/reload -H 'Content-Type: application/json' \
  -d '{"config_path":"/etc/naos-core/device.ini"}'
```

| HTTP status | Response fields | Meaning |
| --- | --- | --- |
| `200` | `"applied":true, "pending":false` | The saved settings are active. |
| `202` | `"applied":false, "pending":true` | Core will apply the settings after the active update cycle. |

Calling this endpoint over TCP returns `403 UNIX_REQUIRED`. A configuration that Core cannot apply returns `503 APPLY_FAILED`.

## Reboot and factory reset

Each request takes an empty body. HTTP `202` with `{"status":"accepted"}` means Core has accepted the reboot request. The device can still be online when the response arrives.

| Request | Effect |
| --- | --- |
| `POST /v1/reboot` | Requests a normal device reboot. |
| `POST /v1/recovery` | Records a factory reset and requests a reboot. **The next boot clears all persistent data on `userdata`**, including writable configuration and application data. |

An active installation can return `409 UPDATE_BUSY`. A restart already requested through these endpoints returns `409 REBOOT_PENDING`.
