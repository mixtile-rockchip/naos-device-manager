# NAOS Core HTTP API

[English](api.md) | **简体中文**

## 连接设备

以下命令在 NAOS 设备上执行。`/etc/naos-core/device.ini` 的 `[http]` 段设置 `enabled=true` 时，默认地址为 `127.0.0.1:8890`。也可以通过权限为 `0600` 的 Unix socket `/run/naos/core.sock` 调用同一组接口。关闭 TCP 监听后，Unix socket 仍可用。

```sh
api=http://127.0.0.1:8890
curl -sS "$api/healthz"
sudo curl -sS --unix-socket /run/naos/core.sock http://localhost/healthz
```

发送 JSON 请求体时，设置 `Content-Type: application/json`。请求体为单个 JSON 对象，最大 4096 字节，字段以对应接口的定义为准。修改设备状态的请求如果带有非空 `Origin` 请求头，或带有 `Sec-Fetch-Site: cross-site`，会返回 `403 CROSS_ORIGIN`。

### 如何读返回值

| 想知道什么 | 看哪里 | 示例 |
| --- | --- | --- |
| 这次 API 调用成功了吗？ | HTTP 状态码 | `200` 表示调用成功，`202` 表示请求已受理，`204` 表示操作成功且响应体为空。 |
| 调用为什么失败？ | 错误响应中的 `error.code` 和 `error.message` | `code` 是供程序判断的错误码，`message` 是原因说明。 |
| 设备上的系统升级完成了吗？ | 升级任务的 `state` | `installed_pending_reboot` 表示已经安装、等待重启。`boot_confirmed` 表示新系统已启动并通过确认。 |

例如，提交相对路径的升级包会返回 HTTP `400` 和以下 JSON。

```json
{"error":{"code":"INVALID_PATH","message":"path must be an absolute local file path"}}
```

## 设备信息

| 接口 | 返回字段 | 含义 |
| --- | --- | --- |
| `GET /healthz` | `status` | `"ok"` 表示 Core 可以响应请求。 |
| `GET /v1/system` | `version` | 当前运行的固件版本，例如 `"0.0.7"`。 |
| `GET /v1/system` | `build_id` | 固件的构建标识，例如 `"20261126T04Z"`。缺失时为 `""`。 |
| `GET /v1/system` | `machine` | 固件声明的板型，例如 `"mixtile-vision1-v3"`。缺失时为 `""`。 |
| `GET /v1/oem` | `sn` | 设备序列号。RK3588 优先读取 OEM 序列号，缺失时读取 CPU 序列号。RK3568 读取 CPU 序列号。均无法取得时为 `"XXXXXXXXXXXXXXXX"`。 |
| `GET /v1/oem` | `mac` | OEM MAC 地址，例如 `"02:00:00:00:00:01"`。RK3568 或无法读取对应字节时为 `""`。 |

Core 无法读取有效固件信息时，`/v1/system` 返回 `503 SYSTEM_INFO_UNAVAILABLE`。其他 SoC 调用 `/v1/oem` 返回 `501 OEM_UNSUPPORTED`。

```sh
curl -sS "$api/v1/oem"
curl -sS "$api/v1/system"
```

## 固件升级

### 提交本地 RAUC 升级包

`POST /v1/update` 接收设备上已有的 `.raucb` 普通文件的绝对路径。先把升级包复制到设备的持久目录，例如 `/userdata/update.raucb`，再提交请求。要立即安装、稍后重启，可将 `reboot` 设为 `false`。

```sh
curl -sS -i -X POST "$api/v1/update" \
  -H 'Content-Type: application/json' \
  -d '{"path":"/userdata/update.raucb","request_id":"release-0.0.7","reboot":false}'
```

HTTP `202` 表示请求已受理。保存返回的任务 ID，设备重启后仍可用它查询这次升级的结果。

```json
{"status":"accepted","path":"/userdata/update.raucb","task_id":"b4f33757-b32a-4440-8244-dba183b2da60","state":"installing"}
```

| 字段 | 出现位置 | 含义 |
| --- | --- | --- |
| `path` | 请求必填，响应回传 | 设备上升级包的绝对路径。 |
| `reboot` | 请求可选 | JSON 布尔值，默认为 `true`，安装完成且通过检查后 Core 会自动请求重启。设为 `false` 时由调用方选择重启时间。 |
| `request_id` | 请求可选 | 调用方指定的重试标识，填写时为 1–128 个 ASCII 字母、数字或 `._:-` 字符。使用相同标识和路径重试时会复用已保存的任务。即使重试时更改或省略 `reboot`，仍沿用首次提交的重启设置。 |
| `task_id` | 响应 | Core 分配的任务 ID。查询任务时同一值位于 `id` 字段。 |
| `status` | 响应 | 固定为 `"accepted"`，表示本次提交请求已受理。 |
| `state` | 响应 | 任务当前所处阶段。按原 `request_id` 重试时，即使任务已经结束，接口仍返回 HTTP `202` 和原任务的当前 `state`。 |

相同 `request_id` 用于其他路径会返回 `409 REQUEST_CONFLICT`。文件不存在时返回 `404 INVALID_PATH`。相对路径、目录或末级为符号链接的路径返回 `400 INVALID_PATH`。已有升级正在进行时可能返回 `409 UPDATE_BUSY`。

RAUC 安装完成、任务进入 `installed_pending_reboot` 时，Core 就会删除本次提交的本地 `.raucb` 文件，`reboot` 为 `true` 或 `false` 时均如此。升级包验签失败、清单校验失败或安装明确失败时，Core 也会删除升级包。安装进行中、RAUC 忙或暂时不可用、安装结果未知时，Core 会保留升级包。如果原路径已换成另一个文件，Core 会保留该文件。

### 查询进度和重启结果

```sh
task_id=b4f33757-b32a-4440-8244-dba183b2da60
curl -sS "$api/v1/update-tasks/$task_id"
```

如果提交时指定了 `"reboot":false`，安装完成后设备继续运行当前系统。等任务进入 `installed_pending_reboot` 后，可在准备切换到新系统时调用 `POST /v1/reboot` 手动重启。

```sh
curl -sS -i -X POST "$api/v1/reboot"
```

| 调用 | HTTP `200` 返回内容 |
| --- | --- |
| `GET /v1/update-tasks/{id}` | 已保存的单个任务，适合跟踪某次升级。ID 不存在时返回 `404 TASK_NOT_FOUND`。 |
| `GET /v1/update-tasks` | 列表为空时返回 `{"tasks":[]}`。每个列表项的结构与单个任务相同。 |
| `GET /v1/update` | RAUC 当前操作的快照，例如 `{"operation":"idle","progress":{"percentage":0,"message":"","depth":0},"last_error":"","pending":false,"result":null}`。若已记录包路径，还会返回 `path`。 |

下面是安装过程中单个任务返回的部分字段。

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

#### 任务状态与安装结果

**判断系统升级是否成功，请在设备重启后查询同一任务，比较 JSON 字符串 `state` 是否为 `"boot_confirmed"`。** `result` 的类型为整数或 `null`，记录 RAUC 安装阶段的完成码。

设备上的 `/v1/*` 接口供应用或脚本调用。通过 hawkBit OTA 升级时，设备主动访问平台的 `/{tenant}/controller/v1/{device}`，平台不会回调设备上的接口。

| 任务的 `state` | 含义 | 调用方如何处理 |
| --- | --- | --- |
| `submitted` | Core 已保存任务。 | 保留任务 ID，继续查询。 |
| `installing` | 本地升级已进入安装阶段。 | 用 `progress` 显示安装进度。 |
| `running_external` | 外部 OTA 更新程序正在处理任务。 | 继续查询同一任务。 |
| `installed_pending_reboot` | 已安装到目标槽，Core 此时清理本次提交的本地升级包。系统升级仍需等待重启并确认启动结果。 | 设备重新上线后按原任务 ID 查询。 |
| `boot_confirmed` | Core 已确认升级后的启动结果。 | 系统升级可标记为成功。 |
| `failed` | 已确定任务失败，包括确认发生回退的情况。 | 查看任务的 `error`。 |
| `unknown` | 现有记录不足以确认结果。 | 查看 `error` 和槽位记录，再决定如何处理。 |

| `result` 的值 | 含义 |
| --- | --- |
| `null` | Core 没有收到对应的安装完成码。空闲、安装中或错过完成通知时都可能出现。 |
| `0` | RAUC 报告安装成功。设备可能仍在等重启。 |
| 非零整数 | RAUC 报告安装失败。 |

例如，升级包写入成功后，设备尝试启动新系统但回退到了旧槽。这时同一任务可以同时返回 **`"result":0` 和 `"state":"failed"`**，任务的 `error` 会说明回退原因。

#### 任务字段

| 任务字段 | 类型 | 含义 |
| --- | --- | --- |
| `id` / `request_id` | 字符串 | `id` 对应提交响应的 `task_id`。`request_id` 是调用方指定或 OTA 更新程序使用的重试标识，有记录时返回。 |
| `source` | 字符串 | `local` 为本地 API 提交，`hawkbit` 为 OTA 更新程序创建。 |
| `created_at` / `updated_at` | UTC 时间字符串 | 任务创建时间和最近更新时间。 |
| `path` / `version` | 字符串，可省略 | 升级包在设备上的路径、要安装的版本。 |
| `target_slot` / `target_bootname` | 字符串 | RAUC 目标槽位名和引导程序使用的槽位名，例如 `rootfs.1` 和 `B`。 |
| `progress` | 对象 | `percentage` 是安装进度百分比，`message` 是当前步骤说明，`depth` 是 RAUC 步骤的嵌套层级。 |
| `updater_exit` | 整数，可省略 | 外部 OTA 更新进程的退出码，与 RAUC 的 `result` 分开记录。 |
| `error` | 字符串，可省略 | 单个任务保存的错误或结果不确定的原因。查询这个任务本身仍可返回 HTTP `200`。 |

<details>
<summary>升级诊断字段</summary>

| 字段 | 用途 |
| --- | --- |
| `action_id` / `external_identity` | 关联的 hawkBit 操作，以及用于识别外部更新进程的 PID、启动标识和配置文件信息。 |
| `manifest_hash` / `images` | 升级包清单的哈希，以及按槽位类别记录的镜像校验值。 |
| `boot_id` / `boot_slot` / `primary` | 创建任务时的 Linux 启动标识，以及 Core 观察到的启动槽和 RAUC 首选槽。 |
| `before` / `installed` | 安装前的槽位快照及确认已写入的槽位记录，可用于核对版本、校验值和安装事务。 |
| `observed_installing` | 为 `true` 表示 Core 观察到 RAUC 处于非空闲状态，默认值省略。 |

</details>

#### RAUC 实时状态

`GET /v1/update` 适合排查设备当前的安装活动。

| 字段 | 含义 |
| --- | --- |
| `operation` / `progress` | RAUC 当前操作，例如 `idle`（空闲），以及安装进度、步骤说明和嵌套层级。 |
| `pending` | `true` 表示 Core 正在等待与所跟踪安装相关的 RAUC 完成通知。 |
| `result` / `last_error` | 已观察到的 RAUC 完成码，以及 RAUC 最近的错误文本。`result` 的取值见上表，`last_error` 无内容时为 `""`。 |
| `path` | 所跟踪升级包的路径，有记录时返回。 |

## 容器管理

`GET /v1/containers` 返回 `naosd` 管理的容器。列表为空时返回 `{"containers":[]}`。

| 列表项字段 | 含义 |
| --- | --- |
| `id` | 容器标识，用于后续启动、停止或重启。 |
| `running` / `status` | `running` 是布尔值，适合程序判断。`status` 是可显示的状态字符串，例如 `"running"` 或 `"stopped"`。 |
| `pid` / `process_start_time` | 运行时记录的主进程 PID 和对应的进程启动计数，用于识别同一进程。判断是否仍在运行请读 `running`。 |
| `bundle` / `rootfs` | 容器 OCI bundle 目录和根文件系统路径。 |
| `created` / `owner` | 运行时记录的创建时间和所有者。 |
| `cgroup_path` | 容器所属的 Linux 控制组路径。 |

`POST /v1/containers/{id}/{action}` 按 ID 操作容器。`action` 可取 `start`、`stop` 或 `restart`。ID 以 ASCII 字母或数字开头，最长 128 个字符，其余字符可使用 ASCII 字母、数字、点、下划线或连字符。

```sh
curl -sS "$api/v1/containers"
curl -sS -X POST "$api/v1/containers/app1/start"
```

启动成功返回 `200` 和 `{"status":"ok","id":"app1","action":"start"}`。常见错误为容器不存在 `404 CONTAINER_NOT_FOUND`、状态冲突 `409 CONTAINER_STATE_CONFLICT`、容器服务不可用 `503 CONTAINERS_UNAVAILABLE`。

## mDNS 服务发布

`PUT /v1/mdns/services/{id}` 创建或更新 Avahi 服务声明。

| 字段 | 出现位置 | 含义 |
| --- | --- | --- |
| `id` | URL 路径，响应回传 | 管理这条声明使用的标识，例如 `web`。以 ASCII 字母或数字开头，最长 64 个字符，其余可使用 ASCII 字母、数字及 `._-`。 |
| `name` | 请求必填 | 局域网客户端看到的服务实例名，例如 `Device web interface`，长度为 1–63 个 UTF-8 字节。 |
| `type` | 请求必填 | 服务类型，例如 `_http._tcp`。末段可为 `_tcp` 或 `_udp`。 |
| `port` | 请求必填 | 客户端连接服务的端口，整数 1–65535。 |
| `host` | 请求可选，响应给出实际值 | 客户端连接的目标主机名。`camera` 会补为 `camera.local`，完整域名保留并去掉末尾的点。自定义名称应能解析到服务地址。 |
| `txt` | 请求可选 | 附加的字符串键值对，例如 `{"path":"/"}`。没有记录时响应省略此字段。 |
| `state` | 响应 | `"configured"` 表示 Core 已保存声明，由 Avahi 在局域网发布。 |

省略 `host` 或传入 `"host":""` 时，使用设备当前的 `.local` 主机名。用相同 `id` 更新服务时，也可用这种方式恢复默认主机名。

```sh
curl -sS -X PUT "$api/v1/mdns/services/web" \
  -H 'Content-Type: application/json' \
  -d '{"name":"Device web interface","type":"_http._tcp","port":8080,"host":"camera","txt":{"path":"/"}}'
```

HTTP `200` 返回已保存的服务声明。

```json
{"id":"web","name":"Device web interface","type":"_http._tcp","port":8080,"host":"camera.local","txt":{"path":"/"},"state":"configured"}
```

| 调用 | 返回 |
| --- | --- |
| `GET /v1/mdns/services` | `200`，`services` 包含已保存的服务声明。列表为空时返回 `{"services":[]}`。 |
| `DELETE /v1/mdns/services/{id}` | `204`，响应体为空。ID 不存在时返回 `404 MDNS_NOT_FOUND`。 |

Core 最多保存 32 个服务声明。字段值无效时返回 `400 INVALID_MDNS_SERVICE`，达到数量上限时返回 `409 MDNS_CONFLICT`，无法访问 Avahi 服务配置时返回 `503 MDNS_UNAVAILABLE`。

## hawkBit OTA

`GET /v1/hawkbit` 返回 HTTP `200` 和本机 OTA 客户端状态。下面是设备关闭 OTA 时的返回示例。

```json
{
  "enabled": false,
  "state": "disabled",
  "heartbeat": {"last_success":"0001-01-01T00:00:00Z","next_poll":"0001-01-01T00:00:00Z","http_status":0},
  "updater": {"phase":"disabled","started_at":"0001-01-01T00:00:00Z","completed_at":"0001-01-01T00:00:00Z","next_run":"0001-01-01T00:00:00Z","exit_code":null,"download_percent":null},
  "recent_logs": []
}
```

| 字段 | 含义 |
| --- | --- |
| `enabled` / `state` | 是否启用 OTA，以及设备上 OTA 客户端的状态，例如 `disabled`、`running` 或 `failed`。 |
| `system_version` / `attributes_error` | 最近读取的系统版本，以及读取或上报设备属性时遇到的错误。有记录时返回。 |
| `heartbeat.last_success` / `heartbeat.next_poll` | 最近一次成功轮询的时间和预计下次轮询时间。 |
| `heartbeat.http_status` | 设备轮询 hawkBit 服务器时的 HTTP 状态码。`0` 表示没有可用的 HTTP 响应码，例如还没轮询或网络连接失败。读取本接口仍可返回 HTTP `200`。 |
| `heartbeat.polling_sleep` / `heartbeat.action` / `heartbeat.error` | 记录的轮询间隔、服务器通知的操作和轮询错误。无相应记录时字段可省略。 |
| `updater.phase` / `updater.task_id` | 外部更新程序的阶段和关联任务 ID。`completed` 表示更新程序已结束。取得任务 ID 后，查询 `/v1/update-tasks/{id}` 的 `state` 判断系统升级结果。 |
| `updater.started_at` / `updater.completed_at` / `updater.next_run` | 本轮开始时间、结束时间和下次计划运行时间。 |
| `updater.pid` / `updater.exit_code` / `updater.error` | 外部更新进程的 PID、退出码和错误说明。没有退出码时为 `null`，没有 PID 或错误说明时相应字段省略。 |
| `updater.download_percent` | 下载进度字段。当前实现返回 `null`，表示没有百分比数据。 |
| `recent_logs` | 最近的更新器日志行，空列表为 `[]`。 |

心跳和更新器的时间字段在还没有相应记录时返回 `"0001-01-01T00:00:00Z"`，界面可显示为“暂无记录”。

`POST /v1/hawkbit/reload` 通过 Unix socket 应用已保存的注册配置。执行 `naos-core hawkbit register` 时，CLI 会自动调用此接口。`config_path` 必须是当前 Core 服务所用配置文件的绝对路径。

```sh
sudo curl -sS -i --unix-socket /run/naos/core.sock \
  -X POST http://localhost/v1/hawkbit/reload -H 'Content-Type: application/json' \
  -d '{"config_path":"/etc/naos-core/device.ini"}'
```

| HTTP 状态码 | `applied` | `pending` | 配置状态 |
| --- | --- | --- | --- |
| `200` | `true` | `false` | 配置已经生效。 |
| `202` | `false` | `true` | 配置已排队，当前更新轮次结束后生效。 |

通过 TCP 调用会返回 `403 UNIX_REQUIRED`。配置无法应用时返回 `503 APPLY_FAILED`。

## 设备重启与恢复出厂设置

两个接口均使用空请求体，受理后返回 HTTP `202` 和 `{"status":"accepted"}`。请按操作目的选择接口。

| 调用 | 设备行为 |
| --- | --- |
| `POST /v1/reboot` | 请求正常重启设备。 |
| `POST /v1/recovery` | 写入恢复出厂标志并请求重启。**下次启动会清空 `userdata` 上的全部持久数据**，包括可写配置和业务数据。 |

正在安装升级包时可能返回 `409 UPDATE_BUSY`。如果已通过上述接口请求重启，再次调用会返回 `409 REBOOT_PENDING`。
