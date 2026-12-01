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

查询成功时返回 HTTP `200`。调用失败时，应用可按 HTTP 状态码和 `error.code` 处理。例如，提交相对路径的升级包会返回 HTTP `400`，响应体如下。

```json
{"error":{"code":"INVALID_PATH","message":"path must be an absolute local file path"}}
```

## 设备信息

| 调用 | HTTP `200` 返回示例 | 说明 |
| --- | --- | --- |
| `GET /healthz` | `{"status":"ok"}` | Core 服务可以响应请求。 |
| `GET /v1/system` | `{"version":"0.0.7","build_id":"20261126T04Z","machine":"mixtile-vision1-v3"}` | 当前运行的固件版本、构建标识和板型。缺少构建标识或板型时，对应字段为空字符串。 |
| `GET /v1/oem` | `{"sn":"0123456789abcdef","mac":"02:00:00:00:00:01"}` | 设备序列号和 OEM MAC 地址。 |

RK3588 优先读取烧录的 OEM 序列号，缺失时读取 CPU 序列号。RK3568 读取 CPU 序列号，`mac` 为空字符串。支持的平台上若读不到有效序列号，`sn` 返回 `XXXXXXXXXXXXXXXX`。其他 SoC 调用此接口返回 `501 OEM_UNSUPPORTED`。Core 无法读取有效固件信息时，`/v1/system` 返回 `503 SYSTEM_INFO_UNAVAILABLE`。

```sh
curl -sS "$api/v1/oem"
curl -sS "$api/v1/system"
```

## 固件升级

### 提交本地 RAUC 升级包

`POST /v1/update` 接收设备上已有的 `.raucb` 普通文件的绝对路径。先把升级包复制到设备的持久目录，例如 `/userdata/update.raucb`，再提交请求。

```sh
curl -sS -i -X POST "$api/v1/update" \
  -H 'Content-Type: application/json' \
  -d '{"path":"/userdata/update.raucb","request_id":"release-0.0.7"}'
```

HTTP `202` 表示请求已受理。保存返回的任务 ID，设备重启后仍可用它查询这次升级的结果。

```json
{"status":"accepted","path":"/userdata/update.raucb","task_id":"b4f33757-b32a-4440-8244-dba183b2da60","state":"installing"}
```

`path` 必填。`request_id` 可选，长度为 1–128 个字符，可使用 ASCII 字母、数字以及点、下划线、冒号和连字符。任务记录保留期间，以相同 ID 和路径重试会返回原任务。相同 ID 用于其他路径会返回 `409 REQUEST_CONFLICT`。文件不存在时返回 `404 INVALID_PATH`。相对路径、目录或末级为符号链接的路径返回 `400 INVALID_PATH`。已有升级正在进行时可能返回 `409 UPDATE_BUSY`。

### 查询进度和重启结果

```sh
task_id=b4f33757-b32a-4440-8244-dba183b2da60
curl -sS "$api/v1/update-tasks/$task_id"
```

| 调用 | HTTP `200` 返回内容 |
| --- | --- |
| `GET /v1/update-tasks/{id}` | 已保存的单个任务对象。常用字段包括 `id`、`source`（`local` 或 `hawkbit`）、`state`、`created_at`、`updated_at`、`progress`、`result` 和 `target_bootname`。任务还可能包含 `request_id`、`path`、`version` 和 `error`。任务 ID 不存在时返回 `404 TASK_NOT_FOUND`。 |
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

本地任务通常从 `submitted` 进入 `installing`。`running_external` 表示外部更新程序正在处理任务。`result` 为 `null` 表示安装结果尚未确定，`0` 表示安装成功，非零表示失败。

任务进入 `installed_pending_reboot` 后，Core 确认安装结果和槽位状态满足条件时会自动重启设备。对于系统升级，设备重新上线后查询同一任务，`boot_confirmed` 表示新系统已通过启动确认。若状态为 `failed` 或 `unknown`，可查看 `error` 和已保存的任务详情。

## 容器管理

`GET /v1/containers` 查询 `naosd` 管理的容器。列表为空时返回 `{"containers":[]}`。每个容器包含 `id`、`pid`、`running`、`status`、`bundle`、`rootfs`、`created`、`owner`、`cgroup_path` 和 `process_start_time`。

`POST /v1/containers/{id}/{action}` 按 ID 操作容器。`action` 可取 `start`、`stop` 或 `restart`。ID 以 ASCII 字母或数字开头，最长 128 个字符，其余字符可使用 ASCII 字母、数字、点、下划线或连字符。

```sh
curl -sS "$api/v1/containers"
curl -sS -X POST "$api/v1/containers/app1/start"
```

启动成功返回 `200` 和 `{"status":"ok","id":"app1","action":"start"}`。常见错误为容器不存在 `404 CONTAINER_NOT_FOUND`、状态冲突 `409 CONTAINER_STATE_CONFLICT`、容器服务不可用 `503 CONTAINERS_UNAVAILABLE`。

## mDNS 服务发布

`PUT /v1/mdns/services/{id}` 创建或更新 Avahi 服务声明。必填字段为 `name`（1–63 个 UTF-8 字节）、`type`（`_service._tcp` 或 `_service._udp`）和 `port`（1–65535）。可选的 `txt` 是字符串键值对。服务 ID 以 ASCII 字母或数字开头，最长 64 个字符，其余字符可使用 ASCII 字母、数字、点、下划线或连字符。

`host` 指定客户端连接服务时使用的主机名。短名称 `camera` 会发布为 `camera.local`。完整域名如 `camera.lab.example` 会保留，末尾可选的点会去掉。自定义名称应能解析到提供服务的地址。省略 `host` 或传入 `"host":""` 时，Core 使用设备当前的 `.local` 主机名。更新同一个服务 ID 时，也可以用这种方式恢复默认值。

```sh
curl -sS -X PUT "$api/v1/mdns/services/web" \
  -H 'Content-Type: application/json' \
  -d '{"name":"Device web interface","type":"_http._tcp","port":8080,"host":"camera","txt":{"path":"/"}}'
```

HTTP `200` 返回已保存的服务声明。`configured` 表示 Core 已保存配置，局域网发布由 Avahi 完成。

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

在线升级期间，`heartbeat` 反映与服务器的通信状态。`updater` 提供更新阶段，并在有记录时返回任务 ID、退出码和下载百分比。使用任务 ID 可以查询安装结果。

`POST /v1/hawkbit/reload` 通过 Unix socket 应用已保存的注册配置。执行 `naos-core hawkbit register` 时，CLI 会自动调用此接口。`config_path` 必须是当前 Core 服务所用配置文件的绝对路径。

```sh
sudo curl -sS -i --unix-socket /run/naos/core.sock \
  -X POST http://localhost/v1/hawkbit/reload -H 'Content-Type: application/json' \
  -d '{"config_path":"/etc/naos-core/device.ini"}'
```

`200` 和 `{"applied":true,"pending":false}` 表示配置已生效。`202` 和 `{"applied":false,"pending":true}` 表示当前更新轮次结束后生效。通过 TCP 调用会返回 `403 UNIX_REQUIRED`。配置无法应用时返回 `503 APPLY_FAILED`。

## 设备重启与恢复出厂设置

两个接口均使用空请求体，受理后返回 HTTP `202` 和 `{"status":"accepted"}`。请按操作目的选择接口。

| 调用 | 设备行为 |
| --- | --- |
| `POST /v1/reboot` | 请求正常重启设备。 |
| `POST /v1/recovery` | 写入恢复出厂标志并请求重启。**下次启动会清空 `userdata` 上的全部持久数据**，包括可写配置和业务数据。 |

正在安装升级包时可能返回 `409 UPDATE_BUSY`。如果已通过上述接口请求重启，再次调用会返回 `409 REBOOT_PENDING`。
