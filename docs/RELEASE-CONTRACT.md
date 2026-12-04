# ZOPS Release Contract v1

> 目的：把「探针任务默认起容器」造成的无关容器/目录压到零，把项目共性固化为固定规约，把差异收敛进一张产品登记表。
> 本契约是**约束与 schema**，不是实现代码。实现时以此为准。

---

## 0. 一句话

- **业务服务**：本地 `zig build` 出 Linux GNU ELF → 上传产物 → `debian:bookworm-slim` 镜像只 `COPY` 二进制 → `docker compose up -d --build`。
- **探针/一次性**：**默认不起容器**，只跑一段有 TTL 的 shell；不占业务端口；用完即清。
- **服务器上禁止编译、禁止 clone 源码、禁止拿临时 job 当 SSH。**

---

## 1. 铁律（禁止项）

| # | 禁止 | 说明 |
|---|---|---|
| F1 | 服务器上编译 | `cargo/go/npm/pnpm/mvn build`、`zig build` 一律禁止。产物在本地或 CI 生成。 |
| F2 | 任意 `docker compose up` | 只有 `kind=backend`（或前端静态）的正规发布能 `compose up -d --build`；探针/oneshot 一律走 `shell`。 |
| F3 | 任意主机 shell | 不给通用 `ops_host_exec`。宿主命令只存在于两个受控面：`probe run`（TTL + 输出截断）与 `release_run` 的停旧/起新/冒烟。 |
| F4 | 探针占业务端口 | 探针 `compose up` 禁用；探针脚本不得 bind 业务端口（`main=8100`、`fms=8105` 等登记表内端口）。 |
| F5 | 临时 job 当 SSH | 诊断走只读工具（`service_read_file` / `env_keys` / `logs_tail` / `caddy_route_for`），不建 job。 |
| F6 | 服务器落源码 | 私有仓库源码、`.git/`、`src/`、`Cargo.toml`、`package.json` 不得出现在部署目录。 |

---

## 2. 目录契约

```
/opt/docker-apps/<name>/
├── <binary>              # zig 产物，Linux GNU ELF，文件名 = name
├── Dockerfile            # debian:bookworm-slim，仅 COPY 二进制
├── docker-compose.yml    # 网络 local、restart always、日志 50m×10
├── deploy.remote.sh      # 发布脚本（只 stop/start/health/smoke，不含编译）
└── .env                  # ZG_<PRODUCT>__* 变量；值不外泄，接口只回键名
```

- 目录内**只允许**产物、Dockerfile、compose、`deploy.remote.sh`、`configs/`、`.env`、运行时 `data/`/`logs/`。
- 出现 `.git/`、`src/`、`Cargo.toml`、`package.json`、`node_modules/` → `release_validate` 判 block。

---

## 3. 镜像契约

| 项 | 值 |
|---|---|
| 基础镜像 | `debian:bookworm-slim` |
| 内容 | **仅 `COPY <binary> .`**（+ 可选 `configs/`） |
| 网络 | `local`（external） |
| 时区 | `TZ=Asia/Shanghai` |
| 重启 | `restart: always` |
| 日志 | `json-file`，`max-size: 50m`，`max-file: 10`，`compress: true` |
| 环境 | `APP_ENV=prod`；业务变量前缀 `ZG_<PRODUCT>__*`（`PRODUCT` 大写，双下划线分隔） |
| 健康检查 | 有 `/health` 则配 healthcheck（`wget -q --spider`，`start_period` 15s，`interval` 30s，`timeout` 3s，`retries` 3） |
| 就绪检查 | `/ready` 可选；有则冒烟前先探 `/ready` |

- 二进制由本地 `zig build -Dtarget=x86_64-linux-gnu`（或 `zigbuild`）产出，**Linux GNU ELF**；`bookworm-slim` 的 glibc 版本兼容 GNU ABI。musl 产物不属于本契约（避免 glibc/musl 混用）。

---

## 4. 命名契约

| 形态 | 规则 | 例 |
|---|---|---|
| 业务后端 | `zenceglow-<product>-server` | `zenceglow-main-server`、`zenceglow-fms-server` |
| 业务前端 | `zenceglow-<product>-web` | `zenceglow-oms-web` |
| 探针/一次性 | 强制 `tmp-` 或 `probe-` 前缀 | `tmp-verify-promo`、`probe-netcheck` |

- `<name>` 同时是目录名、镜像名、容器名、二进制名，四者一致。
- 非 `zenceglow-*` 且非 `tmp-/probe-*` 的命名 → `release_validate` 报 warn（历史兼容不 block）。

---

## 5. 任务规则（job 生命周期）

| 类型 `kind` | 默认执行面 | 能否 compose up | 前缀要求 | TTL |
|---|---|---|---|---|
| `backend` | `docker compose up -d --build` | ✅ 仅此类型 | `zenceglow-<product>-server` | 无（长期） |
| `frontend` | `docker compose up -d --build` | ✅ 静态产物 | `zenceglow-<product>-web` | 无（长期） |
| `oneshot` | 仅 `sh -c`（一次性 shell） | ❌ | `tmp-` | 必填，默认 24h |
| `probe` | 仅 `sh -c`（诊断 shell） | ❌ | `probe-` | 必填，默认 1h |

- **oneshot/probe 默认只跑 shell**，不生成 compose、不占端口、不建容器。
- `job_delete` 支持 `purge=true` 连目录删；删前校验目录在 `/opt/docker-apps/` 下且非根。
- `probe_gc` 按 TTL 清理过期 oneshot/probe：先删记录，`purge=true` 再删目录；容器在跑则拒绝删。
- `job_list` **默认只列 `prod`**（即 `backend`/`frontend`）；`include_probes=true` 才返回 `tmp-`/`probe-` 及历史 oneshot。

---

## 6. 产品登记表（差异收敛点）

> 项目共性进契约（第 2–5 节），差异只在这张表里体现。字段：

| 字段 | 必填 | 说明 | 例 |
|---|---|---|---|
| `product` | ✅ | 产品短名，决定命名与变量前缀 | `main`、`fms` |
| `server` | ✅ | 后端容器/目录名 | `zenceglow-main-server` |
| `web` | 可选 | 前端名（无前端留空） | `zenceglow-oms-web` |
| `port` | ✅ | 宿主端口 | `8100`、`8105` |
| `env_prefix` | ✅ | 环境变量前缀 | `ZG_MAIN__` |
| `health` | ✅ | 健康检查路径 | `/health` |
| `ready` | 可选 | 就绪路径 | `/ready` |
| `public_api` | 可选 | 对外 API 域名（接网关用） | `api.zenceglow.com` |
| `pages` | 可选 | 对外页面域名 | `www.zenceglow.com` |

> 端口登记表（探针禁用的业务端口 = 此表全部 `port` 值）：

| product | server | port | env_prefix | health | ready | public_api | pages |
|---|---|---|---|---|---|---|---|
| main | zenceglow-main-server | 8100 | ZG_MAIN__ | /health | — | api.zenceglow.com | www.zenceglow.com |
| fms | zenceglow-fms-server | 8105 | ZG_FMS__ | /health | /ready | — | — |

- 新建产品**先登记再部署**：未登记 → `release_validate` 报 block。
- 探针/oneshot 脚本命中登记表内端口（bind 或 `curl` 到业务端口除外——探活允许 GET，bind 禁止）→ block。

---

## 7. 工具 schema

### 7.1 release_validate

```json
{
  "name": "release_validate",
  "description": "发布前校验。只读，不落文件。校验：产品已登记、端口未被探针占用、目录文件清单合规、无源码/无编译命令、compose 契约（网络 local / restart / 日志 50m×10 / 时区 / 健康检查 / APP_ENV / ZG_<PRODUCT>__*）、Dockerfile 仅 COPY 二进制且基础镜像为 debian:bookworm-slim、命名合规。返回 checks[].level(ok|warn|block) 与 ready。",
  "permission": "ops.deploy",
  "schema": {
    "type": "object",
    "properties": {
      "product": { "type": "string", "description": "登记表 product，如 main / fms" },
      "name": { "type": "string", "description": "服务名，默认 zenceglow-<product>-server" },
      "compose": { "type": "string", "description": "完整 docker-compose.yml（可选，缺省读目录内已有）" },
      "dockerfile": { "type": "string", "description": "完整 Dockerfile（可选）" },
      "binary": { "type": "string", "description": "二进制文件名（可选，默认 = name）" }
    },
    "required": ["product"],
    "additionalProperties": false
  },
  "returns": {
    "ready": "boolean",
    "checks": [{ "level": "ok|warn|block", "code": "string", "message": "string" }],
    "product_row": "登记表命中的那一行（未命中为 null）"
  }
}
```

### 7.2 release_upload

```json
{
  "name": "release_upload",
  "description": "上传二进制产物到 /opt/docker-apps/<name>/。二进制必须是本地 zig 生成的 Linux GNU ELF；会校验 ELF magic + GNU ABI 标记，非 GNU 拒绝。",
  "permission": "ops.deploy",
  "schema": {
    "type": "object",
    "properties": {
      "name": { "type": "string" },
      "content": { "type": "string", "description": "base64 编码的产物（大文件走 HTTP /api/ops/release/upload，curl -T）" },
      "sha256": { "type": "string", "description": "产物 sha256，上传后比对" }
    },
    "required": ["name"],
    "additionalProperties": false
  },
  "returns": { "ok": "boolean", "name": "string", "sha256": "string", "size": "integer", "elf": "x86_64-gnu" }
}
```

### 7.3 release_run

```json
{
  "name": "release_run",
  "description": "执行发布。流程：停旧(replace) → compose up -d --build → 轮询 healthy(/health) → 可选 /ready → 冒烟(smoke) → 接网关(可选)。任一步失败自动回切到旧容器。replace=old_name 指定要替换的旧容器名，先停它再起新的。",
  "permission": "ops.deploy",
  "schema": {
    "type": "object",
    "properties": {
      "name": { "type": "string", "description": "新服务名" },
      "replace": { "type": "string", "description": "要替换的旧容器名；留空不替换" },
      "wait_healthy_ms": { "type": "integer", "description": "等 healthy 的最长毫秒，默认 60000" },
      "smoke_url": { "type": "string", "description": "冒烟 URL，默认 http://127.0.0.1:<port>/health" },
      "route_domain": { "type": "string", "description": "要切网关的域名（可选，切完 reload）" }
    },
    "required": ["name"],
    "additionalProperties": false
  },
  "returns": { "ok": "boolean", "run_id": "string", "old_stopped": "boolean", "rolled_back": "boolean", "smoke": "object" }
}
```

> **release_run(replace=old_name) 语义**：停旧 → 起新 → 等 healthy → 冒烟；**失败自动回切**（重启旧容器、恢复网关指向）。这是唯一合法的「停旧起新」路径。

### 7.4 release_smoke

```json
{
  "name": "release_smoke",
  "description": "发布后冒烟：GET 指定 URL，带轮询与重试，避免容器未就绪误判失败。只读。",
  "permission": "ops.service.read",
  "schema": {
    "type": "object",
    "properties": {
      "url": { "type": "string" },
      "expect_status": { "type": "integer", "description": "期望状态码，默认 200" },
      "retries": { "type": "integer", "description": "默认 30" },
      "interval_ms": { "type": "integer", "description": "默认 2000" }
    },
    "required": ["url"],
    "additionalProperties": false
  },
  "returns": { "ok": "boolean", "status": "integer", "elapsed_ms": "integer", "attempts": "integer" }
}
```

### 7.5 release_status

```json
{
  "name": "release_status",
  "description": "查某次发布的实时状态：起容器了吗、healthy 了吗、冒烟过了吗。",
  "permission": "ops.service.read",
  "schema": { "type": "object", "properties": { "run_id": { "type": "string" } }, "required": ["run_id"], "additionalProperties": false },
  "returns": { "status": "running|success|failed|rolled_back", "container": "object", "healthy": "boolean", "smoke": "object" }
}
```

### 7.6 service_read_file

```json
{
  "name": "service_read_file",
  "description": "只读：读部署目录内文本文件（compose / Dockerfile / deploy.remote.sh / configs）。.env 默认只回键名。路径必须是部署目录内相对路径。",
  "permission": "ops.service.read",
  "schema": {
    "type": "object",
    "properties": {
      "name": { "type": "string" },
      "path": { "type": "string" },
      "max_bytes": { "type": "integer", "description": "默认 65536，上限 262144" },
      "keys_only": { "type": "boolean", "description": "true = 只回键名、值打码" }
    },
    "required": ["name", "path"],
    "additionalProperties": false
  }
}
```

### 7.7 service_env_keys

```json
{
  "name": "service_env_keys",
  "description": "只读：列出某服务的环境变量**键名**（不返回值）。核对 ZG_<PRODUCT>__* 前缀、配置名迁移用。",
  "permission": "ops.service.read",
  "schema": { "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"], "additionalProperties": false },
  "returns": { "name": "string", "keys": ["ZG_MAIN__DB_DSN", "APP_ENV"] }
}
```

### 7.8 port_owner

```json
{
  "name": "port_owner",
  "description": "只读：查某个宿主端口被谁占用（进程 / 容器 / 部署任务）。发布前必查，别撞端口。",
  "permission": "ops.system.read",
  "schema": { "type": "object", "properties": { "port": { "type": "integer" } }, "required": ["port"], "additionalProperties": false },
  "returns": { "port": 8100, "owner": "container|process|deploy_job|free", "detail": "string", "is_business_port": "boolean" }
}
```

### 7.9 caddy_route_for

```json
{
  "name": "caddy_route_for",
  "description": "只读：查某个域名当前反代到哪个容器/端口。切网关前先查，别写错 target。",
  "permission": "ops.gateway.read",
  "schema": { "type": "object", "properties": { "domain": { "type": "string" } }, "required": ["domain"], "additionalProperties": false },
  "returns": { "domain": "string", "target": "string", "port": "integer", "container": "string" }
}
```

### 7.10 logs_tail

```json
{
  "name": "logs_tail",
  "description": "只读：读服务或容器日志末尾。",
  "permission": "ops.service.log",
  "schema": { "type": "object", "properties": { "name": { "type": "string" }, "tail": { "type": "integer", "description": "默认 100" } }, "required": ["name"], "additionalProperties": false }
}
```

### 7.11 job_delete

```json
{
  "name": "job_delete",
  "description": "删部署任务。purge=true 连目录一起删。容器在跑则拒绝。oneshot/probe 收尾用。",
  "permission": "ops.deploy",
  "schema": { "type": "object", "properties": { "name": { "type": "string" }, "purge": { "type": "boolean" } }, "required": ["name"], "additionalProperties": false },
  "returns": { "ok": "boolean", "name": "string", "purged_dir": "boolean" }
}
```

### 7.12 probe_gc

```json
{
  "name": "probe_gc",
  "description": "清理过期 oneshot/probe 任务（按 TTL）。先删记录，purge=true 再删目录；容器在跑则跳过并报告。",
  "permission": "ops.deploy",
  "schema": {
    "type": "object",
    "properties": {
      "older_than_h": { "type": "integer", "description": "只清理早于 N 小时前的，默认 24" },
      "purge": { "type": "boolean", "description": "是否连目录删" },
      "dry_run": { "type": "boolean", "description": "只列不删，默认 true" }
    },
    "additionalProperties": false
  },
  "returns": { "matched": "integer", "deleted": "integer", "skipped_running": ["string"], "dry_run": "boolean" }
}
```

### 7.13 job_list

```json
{
  "name": "job_list",
  "description": "列部署任务。默认只列 prod（backend/frontend）；include_probes=true 才列 tmp-/probe-/oneshot。",
  "permission": "ops.system.read",
  "schema": {
    "type": "object",
    "properties": { "include_probes": { "type": "boolean", "description": "默认 false" } },
    "additionalProperties": false
  },
  "returns": { "jobs": ["object"], "total": "integer", "probe_count": "integer" }
}
```

### 7.14 probe run（探针执行）

```json
{
  "name": "probe_run",
  "description": "跑一段一次性 shell（诊断/核对）。默认不起容器、不占端口、不建长期 job。TTL 到期由 probe_gc 清。禁止交互、禁止绑定业务端口。输出截断 8KB。",
  "permission": "ops.deploy",
  "schema": {
    "type": "object",
    "properties": {
      "name": { "type": "string", "description": "强制 tmp- 或 probe- 前缀，否则拒绝" },
      "command": { "type": "string", "description": "sh -c 执行的命令" },
      "ttl_h": { "type": "integer", "description": "默认 24（tmp）/ 1（probe）" },
      "timeout_ms": { "type": "integer", "description": "默认 30000" }
    },
    "required": ["name", "command"],
    "additionalProperties": false
  },
  "returns": { "run_id": "string", "exit_code": "integer", "output": "string", "truncated": "boolean", "ttl_h": "integer" }
}
```

---

## 8. 校验清单（release_validate 的 checks 全集）

| code | 级别 | 校验项 |
|---|---|---|
| `product_registered` | block | product 在登记表内 |
| `name_valid` | block | 命名符合 `zenceglow-<product>-server/web` 或 `tmp-/probe-` |
| `binary_gnu_elf` | block | 二进制为 Linux GNU ELF（ELF magic + GNU ABI） |
| `no_source_in_dir` | block | 目录无 `.git/`、`src/`、`Cargo.toml`、`package.json`、`node_modules/` |
| `no_build_in_script` | block | deploy.remote.sh / compose 无 `cargo/go/npm/pnpm/mvn/zig build` |
| `base_image` | block | Dockerfile 基础镜像 = `debian:bookworm-slim` |
| `copy_only_binary` | block | Dockerfile 仅 `COPY` 二进制（+ configs/），无源码复制 |
| `network_local` | block | compose 网络 `local`（external） |
| `restart_always` | warn | `restart: always` |
| `log_rotation` | warn | `json-file` 50m×10 compress |
| `timezone` | warn | `TZ=Asia/Shanghai` |
| `app_env_prod` | block | `APP_ENV=prod` |
| `env_prefix` | warn | 变量前缀 = `ZG_<PRODUCT>__` |
| `healthcheck` | warn | 有 `/health` 则配 healthcheck；无则提示 |
| `ready_optional` | ok | `/ready` 可选，有则冒烟前探 |
| `port_free` | block | port 未被占用（`port_owner`）；探针不得 bind 业务端口 |
| `probe_no_container` | block | oneshot/probe 任务不得生成 compose/容器 |

---

## 9. 落地优先级

| 优先级 | 事项 | 产出 | 依赖 | 状态 |
|---|---|---|---|---|
| **P0** | 产品登记表 + `release_validate` | 差异收敛、发布前硬校验 | 无 | ✅ 已落地 |
| **P0** | oneshot/probe 禁容器 + `probe_gc` 清理 | 根除「探针起容器」 | P0 登记表 | ✅ 已落地 |
| **P1** | `release_smoke` / `port_owner` / `service_env_keys` | 补齐只读诊断，替代临时 job | 无 | ✅ 已落地 |
| **P1** | `release_run(replace=old_name)` | 停旧起新、healthy、冒烟、失败回切 | P0 校验 | ✅ 已落地 |
| **P2** | `release_upload`（ELF 校验）/ `service_read_file` / `caddy_route_for` / `logs_tail` | 完整发布闭环 | P1 | ✅ 已落地 |
| **P2** | `job_list`（默认 prod、include_probes）/ `job_delete`（purge） | 收敛历史垃圾、探针收尾 | P0 | ✅ 已落地 |

---

## 10. 迁移与收尾

1. 历史 `zops-*` / `tmp-*` / `flashsync-verify*` 探针任务：`job_list(include_probes=true)` → 逐个 `job_delete(purge=true)`。
2. 存量业务服务补登记表（main/fms/oms/ershou/shop/payment/team…），字段缺失的标 warn 提示补齐。
3. 旧 `alpine:3.20` 镜像与旧 `deploy.sh` 命名保留读取兼容，但**新发布一律走新契约**（`debian:bookworm-slim` + `deploy.remote.sh`）。
