# 部署剧本

用户说"把这个项目部署上去"时照这个走。目标：**别再手写一遍 Docker 配置** ——
这台机器上跑了二十来个服务，端口怎么分、网络怎么连、日志怎么转、反代怎么写，
都有既定习惯，照着抄一遍就行。

## 〇、两条铁律

### 1. 所有操作都经过 ZOPS

**不要 SSH 上去、不要在服务器上直接敲 docker、不要绕过面板改文件。**

走 ZOPS 的动作会进审计日志（谁在什么时候把什么改成什么样）。绕过面板做的改动，
出了问题没人查得到是从哪来的。工具不够用时，**停下来告诉用户缺什么**，不要自己
想办法绕过去。

### 2. 服务器只收产物：源码不落地、编译不执行

**代码在本地或 CI 编好，只把运行需要的产物传上来。** 两条默认规则，唯一的例外写在 2.1：

1. **私有项目不许在服务器上 `git clone` / `git pull` / 上传整棵源码树。**
2. **不许在服务器上跑任何构建 / 编译动作（这条没有例外）。**

#### 2.1 私有项目：源码不许上服务器

`git clone` **闭源 / 私有项目**到 `/opt/docker-apps/<name>/` 是违规操作，不是"图方便"。
理由：

- **源码就是攻击面**：业务逻辑、内部接口、写死的密钥常量、完整的提交历史，
  一旦 `.git/` 落在服务器上，面板的文件浏览、任何容器逃逸、任意一次误配置都能读到。
  服务器上该只有"跑起来需要的东西"，不是"这东西怎么写的"。
- **磁盘和备份会被撑大**：一个中等仓库带 `.git` 就是几百 MB，备份、镜像层全跟着涨。
- **它会诱导下一步编译**：源码在机器上，几乎必然有人在上面 `cargo build`。

**例外：开源项目可以 clone。** 代码本来就公开，不存在泄漏面；如果它还**轻量**，
直接 clone 部署是合理的。三个条件都要满足：

| 条件 | 说明 |
|---|---|
| 代码公开 | 公开仓库 + 有 LICENSE，谁都能看，clone 不增加暴露 |
| 体积小 | 仓库几十 MB 以内，没有大文件、大依赖历史 |
| 不需要构建 | clone 下来直接能跑：静态站、PHP、Python/Shell 脚本、单文件服务 |

典型可以用：一个开源状态页、一个小工具、一个静态博客主题。典型**不行**：
Rust / Go / 前端工程 —— 它们都要编译，回到"本地构建 + 传产物"。

私有项目的正确做法：本地 clone → 本地构建 → 上传产物。需要留版本记录就把 commit
hash 写进部署任务的备注里，而不是把仓库搬上来。

服务器目录里应该只有这些：产物（二进制 / `dist/` / `package.tgz`）、只 `COPY` 的
`Dockerfile`、`docker-compose.yml`、`deploy.sh`、`configs/`、运行时生成的
`data/` `logs/`；开源克隆的项目除外，但里面也只能有它运行需要的东西。出现私有项目的
`.git/`、`src/`、`Cargo.toml`、`package.json` 这类源码文件，就是违规。

#### 2.2 不许编译

这不是风格问题，是资源问题：这台机器同时在给线上服务干活，编译会把 CPU、内存、
磁盘 IO 一把吃掉 —— Rust 一次 `cargo build --release` 能占满所有核跑十几分钟，
负载直接顶到告警线（面板会真的发一条「压力告警：负载 90%」）。编译完还留下几个 GB
的 `target/`，下一次磁盘告警就是它。

明确不允许，包括但不限于：

| 生态 | 不许在服务器上执行 |
|---|---|
| Rust | `cargo build` / `cargo build --release` / `cargo install` |
| Go | `go build` / `go install` |
| Node / 前端 | `npm install` + `npm run build` / `pnpm build` / `yarn build` / `vite build` |
| JVM | `mvn package` / `gradle build` |
| 容器 | Dockerfile 里的编译阶段（`FROM golang` / `FROM rust` / `FROM node` 后面接 `RUN … build`） |

对应的正确做法：

- **后端**：本地（或 CI）`cargo build --release` → 上传二进制产物 → 镜像里只有
  `FROM alpine` + `COPY <二进制名>`；
- **前端**：本地 `pnpm build` → 上传 `dist/` → 镜像里只有 `FROM caddy:alpine` +
  `COPY ./dist`；
- **需要构建期代码生成的项目（Prisma、.NET、TS 类型产物等）**：同样在本地做完，
  把生成好的产物一起带上来。

`docker compose up -d --build` 是允许的 —— 它只是把**已经传上来的产物**打成镜像层，
不做编译。判据：**Dockerfile 里有没有 `RUN cargo build` / `go build` /
`npm run build` 这类命令。有就是错的。**

如果 agent 手上只有源码、必须编译才能部署：**停下来，让用户在本地构建后把产物发
过来**。不要"就这一次"在生产机上 clone + 编。

## 一、部署任务通道（推荐路径）

部署 = **一个目录 + 产物 + 脚本 + 记录**。手动（用户在面板上点）和 agent 自动部署
走的是同一批记录：`deploy_jobs` / `deploy_runs`，谁在什么时候部署了什么、结果如何、
绑到哪个容器，事后都查得到。

### 先判断项目属于哪种

| 情况 | 怎么做 |
|---|---|
| 项目自带完善的 Dockerfile / compose | 直接用，但先看铁律 2：Dockerfile 里只能 COPY 产物，不能有编译阶段 |
| 没有 Docker 配置 | 照第四节写一份**只封装产物**的 Dockerfile + compose |
| 产物是发布包（tgz / dmg / 二进制） | 用第四节的脚本模板：解包 → 装进镜像（只 COPY）→ 起服务 |
| 手上只有 Git 仓库地址 / 源码 | 私有项目**不 clone**；开源且轻量的可以直接 clone（见 2.1），要编译的仍然本地构建传产物 |

### agent 的六步

| 步骤 | 手段 |
|---|---|
| 1. 建任务（= 建 `/opt/docker-apps/<name>/` **并写好规范骨架**） | `ops_deploy_job_create`（带 `kind`：`backend` 发布一个宿主端口 / `frontend` 不发布） |
| 2. 传文本产物（配置、附加文件） | `ops_deploy_job_put_file` |
| 3. 传二进制产物（tgz / dmg） | HTTP 上传：<br>`curl -T package.tgz -H "Authorization: Bearer <令牌>" "<面板地址>/api/ops/deploy/job/upload?id=<name>&path=package.tgz"` |
| 4. 写部署脚本 | `ops_deploy_job_put_script` |
| 5. 执行（**先让用户确认**） | `ops_deploy_job_run` |
| 6. 拉进度 | `ops_deploy_job_log`（带上次的 `offset` 接着拉，`finished=true` 就是跑完） |

**建任务这一步已经把规范写进去了**：`docker-compose.yml`（网络 `local`、`restart: always`、
`TZ=Asia/Shanghai`、日志轮转 50m×10、前端不发布端口 / 后端发布一个）、`Dockerfile`
（前端 `caddy:alpine` + `./dist`；后端 alpine + 二进制名 = 应用名）、`deploy.sh`
（生成好的部署脚本，已经落库成这个任务的脚本）。目录里**已有的文件不会被覆盖** ——
纳管一个手写过的服务不会把它的配置冲掉。

所以第 2、4 步通常只是"替换产物、按需微调"，不是从零写 compose。改端口、加挂载这类
改动请直接改目录里那份 compose，别在别处另起一份。

部署脚本在 `/opt/docker-apps/<name>/` 里以 `sh -c` 执行（开头等于已经 `set -e`）。
脚本要能重复跑：第二次部署是覆盖前一次的，不是从头来。

### 手动部署（用户自己在面板做）

面板「部署」页三步走 —— ① 建任务并上传产物 ② 编辑部署脚本 ③ 点执行，页面实时显示
日志。agent 要做的是把这三步准备到位，别替用户点执行。

## 二、先看现状，别拍脑袋

1. `ops_deploy_job_list` —— 这个服务是不是已经有部署任务了，别重复建。
2. `ops_port_list` —— 谁占了哪些端口，还空着哪几个。**部署前必跑这一条**。
3. `ops_container_list` / `ops_deploy_list` —— 已经跑着什么，命名和端口什么风格。
4. `ops_caddyfile_get` —— 现有站点怎么写的。最新的那一段就是模板，别自创格式。
5. `ops_system_overview` —— 磁盘够不够。不够先说，别部署到一半失败。

## 三、这台机器的既有习惯

| 事项 | 习惯 |
|---|---|
| 部署目录 | `/opt/docker-apps/<服务名>/` |
| 容器名 / 镜像名 | 就是服务名（`zenceglow-server`），只在本机构建，不推仓库 |
| 网络 | 外部网络 `local`；有的项目用专属网络（如 `yueqixing`） |
| 时区 | `TZ=Asia/Shanghai` |
| 重启策略 | `restart: always` |
| 日志 | `logging: json-file`，`max-size: 50m`，`max-file: 10`，`compress: true` |
| 前端 | **本地**构建成静态文件、上传 `dist/` → `caddy:alpine` 或 node standalone → **不发布宿主端口**，由网关按容器名反代 |
| 后端 | 发布一个宿主端口 → 网关反代 `localhost:<端口>` |
| 数据 | 命名卷，或 `./data`、`./logs`、`./configs` 目录挂载 |
| 健康检查 | 有 `/health` 就加 `healthcheck`，没有就跳过 |

端口是这套部署里唯一会冲突的资源，所以**只从 `ops_port_list` 的 `suggested` 里挑**，
不要自己编一个。8000-9999 是既有区间。

## 四、参考模板

### Dockerfile：后端二进制

```dockerfile
FROM alpine:3.20
WORKDIR /app
RUN addgroup -g 1001 -S appgroup && adduser -u 1001 -S appuser -G appgroup \
    && mkdir -p /app/data && chown -R appuser:appgroup /app
COPY <二进制名> .
COPY configs ./configs
USER appuser
EXPOSE <端口>
ENV PORT=<端口>
CMD ["./<二进制名>"]
```

### ❌ 禁止的写法：在镜像里编译

下面这样写等于让服务器替你编译 —— **不允许**。Rust / Go / Node 都一个道理：

```dockerfile
# ❌ 不要这样
FROM rust:1.83 AS build
COPY . .
RUN cargo build --release        # 生产机上跑这个 = 拉满 CPU 十几分钟

FROM alpine:3.20
COPY --from=build /target/release/app .
```

正确做法是本地编好、只传 `/target/release/app` 这一个文件，Dockerfile 从
`FROM alpine` 开始，`COPY app .` 就结束。镜像里不出现源码、`Cargo.toml`、
`target/`。

### Dockerfile：前端静态站

```dockerfile
FROM caddy:alpine
COPY ./dist /srv
COPY Caddyfile /etc/caddy/Caddyfile
```

（`caddy:alpine` 的默认站点根是 `/srv`；SPA 需要 fallback 时在 Caddyfile 里写
`try_files {path} /index.html`。**`dist/` 是本地 `pnpm build` 的产物**，不要在
服务器上跑 `npm install && npm run build`。）

### docker-compose.yml：后端

```yaml
services:
  <服务名>:
    image: <服务名>
    build:
      context: .
      dockerfile: Dockerfile
    container_name: <服务名>
    hostname: <服务名>
    restart: always
    environment:
      - TZ=Asia/Shanghai
      - SERVER_ENV=prod
    volumes:
      - ./logs:/app/logs
      - ./data:/app/data
      - /etc/localtime:/etc/localtime:ro
    ports:
      - "<端口>:<端口>"
    logging:
      driver: json-file
      options: { max-size: "50m", max-file: "10", compress: "true" }
    healthcheck:
      test: ["CMD", "wget", "--no-verbose", "--tries=1", "--spider", "http://127.0.0.1:<端口>/health"]
      interval: 30s
      timeout: 3s
      retries: 3
      start_period: 15s
networks:
  default:
    external: true
    name: local
```

### docker-compose.yml：前端静态

```yaml
services:
  <服务名>:
    image: <服务名>
    build:
      context: .
      dockerfile: Dockerfile
    container_name: <服务名>
    hostname: <服务名>
    restart: always
    environment:
      - TZ=Asia/Shanghai
    networks:
      - local
networks:
  local:
    external: true
    name: local
```

### 部署脚本模板（有发布包时）

在 `/opt/docker-apps/<服务名>/` 里执行，工作目录就是这个目录：

```sh
# 1. 解开产物
tar zxvf package.tgz -C ./

# 2. 摆成镜像要的样子（二进制直接摆在目录里 / 前端是 dist/）
rm -rf ./bin
mv -f ./<服务名>/* ./

# 3. 打成镜像并起服务。compose 会自己重建同名容器，不需要先 docker rm。
#    这里只有 --build（把目录里的产物打进镜像层），不做任何编译。
docker compose up -d --build

# 4. 冒烟：有 /health 就探一下，别只看 compose 说了什么
#    ⚠️ 容器刚起时是 health: starting，服务往往还没监听 —— 单发一次 curl
#    会 Connection reset，把一次成功的部署误判成失败。必须轮询等待：
ok=""
for i in $(seq 1 30); do
  if curl -fsS -m 3 http://127.0.0.1:<端口>/health >/dev/null 2>&1; then ok=1; break; fi
  sleep 2
done
[ -n "$ok" ] || { echo "冒烟失败：<端口> 60 秒内没探通"; exit 1; }
echo "冒烟通过"
```

**冒烟是硬规矩**：接管已有任务改脚本时同样适用。没有 `/health` 的服务，
探测 TCP 端口（`curl -fsS -m 3 http://127.0.0.1:<端口>/` 也行），同样轮询。
轮询窗口内探不通再退出非 0 —— 那才是真失败。

## 五、体检与验证

单个 compose 的体检还是走 `ops_deploy_plan`：端口撞车、缺 `restart` / 日志轮转 /
时区 / `local` 网络、明文凭据，一次报全。

**能自己解决的不要问用户**：`restart` / 日志轮转 / 时区 / 网络 / 明文密钥改 `.env`
这几项按第三节的风格补上就行，补完说一句。

跑完部署后：

1. `ops_deploy_job_log` 看到脚本退出码 0。
2. `ops_container_list` 确认新容器 state 是 running、名字对得上。
3. 起了但功能不对 → `ops_container_logs` 看具体报错。
4. 发布了端口就冒烟（按第四节的轮询写法，别单发一次 curl 就下结论）。
5. 接网关：`ops_caddyfile_get` 先备份 → 加一段 → **确认后** `ops_caddyfile_put` →
   `ops_gateway_reload` → 实际访问一次域名。
6. `ops_notify_send`，`event` 用 `deploy`，说清端口、健康检查、域名。

## 六、几条别踩的

- **别拿部署任务当 shell**：看目录用 `ops_deploy_job_files`，读文件用
  `ops_deploy_job_read_file`，探活用 `ops_http_probe`，看容器配置用
  `ops_container_inspect`。一次性任务跑完用 `ops_deploy_job_delete`（`purge=true`）
  把记录和目录都收掉。
- **别把私有仓库 clone 上服务器**（铁律 2.1）：源码落在机器上就是泄漏面。开源且
  轻量的项目可以直接 clone；私有项目一律本地构建、只传产物。
- **别在服务器上编译**（铁律 2.2）：`cargo build` / `go build` / `npm run build` /
  `mvn package` 一律不行。Rust 尤其明显 —— 一次 release 编译占满所有核十几分钟，
  还留下几个 GB 的 `target/`。只有源码就先停下，让用户传产物。
- **别把密钥写进 compose**：用同目录 `.env` 加 `${VAR}`，compose 只管路径和端口。
- **冒烟别单发一次 curl**：容器刚起是 `health: starting`，服务还没监听，单次探测
  必然 Connection reset，把成功的部署误判成失败。按第四节的轮询写法等它起来。
- **别动别人的容器**：这台机器上跑着好几个项目，`docker compose down` 只能在自己
  那个目录里执行。
- **别用 `docker rm -f` 再起**：`docker compose up -d` 会自己重建变更过的容器；
  先删容器反而会在重建失败时把服务留在地上。
- **磁盘先看**：镜像打包很吃盘，`ops_system_overview` 里磁盘 90% 以上先跟用户说。
- **端口报冲突**：`bind: address already in use` 就是端口被抢了，回第一步重挑一个，
  不要 kill 掉占用它的进程。
- **别为小事打断用户**：能按既有风格自己补的直接补；只有"会导致生产事故"和
  "用户才有决定权"的事才停下来问，并且要带上"可以忽略"这个选项。
