# 配置

`molehill` 从配置文件判断运行模式:`[server]`、`[client]`、`[transparent]`
三者中至少要出现一个,如[快速开始](../README.zh.md#快速开始)中的示例。文件
可以包含多个块,但此时必须用 `--server` / `--client` / `--transparent` 选定
模式;不带标志时进程拒绝猜测。一台机器要扮演两种角色,就跑两个进程。

开箱即用的配置、systemd 单元与容器部署见[部署与示例](./deployment.zh.md)。

加密与 Noise 密钥的更多细节见[传输层文档](./transport.zh.md)。

页面索引:

- [如何配置](#如何配置)
- [部署拓扑：1-N、N-1 与 N-N](#部署拓扑1-nn-1-与-n-n)
- [选择配置(决策树)](#选择配置决策树)
- [动态服务注册](#动态服务注册)
- [多路复用(`multiplex` 特性)](#多路复用multiplex-特性)
- [透明(L3)服务](#透明l3服务)
- [日志](#日志)
- [调优](#调优)
- [状态 API](#状态-api)
- [示例与部署](#示例与部署)
- [使用说明](#使用说明)
- [故障排查](#故障排查)

## 如何配置

**服务定义归客户端所有**,服务端只拥有策略:

- 客户端在自己的配置里声明每个要转发的服务——包括它应该暴露的公网地址
  (`remote_bind_addr`)。
- 服务端**没有**任何按服务的配置。客户端连接时在运行时注册服务;服务端
  在暴露任何端口前,都会用 `allow_ports` 白名单校验每次注册。
- 客户端与服务端用各自的 Noise 密钥鉴权:服务端按客户端身份的静态公钥与端口范围
  授权每个客户端身份,客户端则把要拨的每个服务端声明成一个命名 profile。
- 每个配置文件都以 `config_version = 2` 开头。版本 1 的配置不再被读取;见
  [从 v1.0 迁移到 v1.1](#从-v10-迁移到-v11)。

一个进程只运行在**三种模式之一**,由配置文件表明是哪一种:`[server]`、
`[client]`(转发)或 `[transparent]`(L3——见[透明(L3)服务](#透明l3服务))。
模式是**进程**的属性——它的能力、它的 socket、它的 TUN 设备——所以同时写了
两张表的文件需要用一个标志选定模式,而一台想扮演两种角色的机器就跑两个进程。
`--server` / `--client` / `--transparent` 覆盖文件里的声明。

典型配置步骤:

1. 为每台主机生成一对 X25519 密钥(见
   [传输层文档](./transport.zh.md));密钥就是客户端的身份。要用状态 API 时,再用
   `molehill --gen-token` 生成它的 bearer token(32 字节随机数,小写十六进制)。
2. 编写 `server.toml`:`[server]` 里的 `allow_ports` 白名单、`[server.control].bind_addr`、
   `[server.noise].private_key`,以及每个客户端一个 `[server.clients.<name>]`(它的
   `public_key`,可选它自己的 `allow_ports`)。
3. 编写 `client.toml`:`[client.identities.<name>]`(你的私钥)、
   `[client.servers.<name>]`(服务端地址、identity 与服务端公钥),每个服务一个
   `[client.services.<name>]` 块:`local_addr`(你的服务监听的地址)、`remote_bind_addr`
   (公网端点)与 `server = "<profile>"`。
4. 先启动服务端,再启动客户端。两端都会持续运行;服务端不可达时客户端
   会自动重试。

### 服务端 profile 与主机身份

每个 `[client]` 块都是同一套模型:客户端持有命名的服务端 profile
(`[client.servers.<name>]`)与命名的主机 Noise 身份(`[client.identities.<name>]`),
每个服务用 `server = "<名称>"` 指明它属于哪个 profile。

```toml
config_version = 2

[client.identities.office]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # security-scan:allow documentation example key

[client.servers.edge]
control_addr = "203.0.113.10:2333"
data_addr = "203.0.113.10:2343" # 可选;默认等于 control_addr
identity = "office"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # security-scan:allow documentation example key
noise.data_enable = true # 该 profile 下服务的默认值

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
```

- `[client.identities.<name>]` 必须有 `private_key`:一个主机的 Noise 私钥,base64 32 字节。
- `[client.servers.<name>]` 必须有 `control_addr`、`identity`(引用
  `[client.identities]` 下的条目)与 `noise.public_key`(服务端公钥)。
  还可以设 `data_addr`(默认等于 `control_addr`)、`enabled`(默认 `true`)、
  `tunnels`(池宽度,默认 4)、`retry_backoff_max`、`heartbeat_timeout`、
  `carrier`(`auto` 保持实测策略;`mhd`
  从数据报载体起步并仍可回退;`tcp` 对该服务端永不拨 `mhd`)与 `noise.data_enable`。
- profile 拥有全部会话级设置:端点、身份、池宽度、重连上限、心跳超时、carrier 与数据加密。
  服务不能覆盖它们——服务块只有自己的协议、`local_addr`、`remote_bind_addr`、`server`、
  `enabled` 与 UDP 键。共用同一个服务端 profile 的服务共用一条控制会话及其数据池。
- `[client.servers.<name>]` 上的 `enabled = false` 让该 profile 的全部服务保持声明，
  但既不启动这些服务，也不为这个 profile 打开会话;这些服务仍以 `disabled` 列出。
  不设置或设为 `true` 则启动。开启热重载时，只改这个开关会作为这些服务的停止/启动
  来应用，不重启客户端实例;修改 profile 的其他任何键仍会重启。它就是 1-N 部署里
  摘除一台服务器的开关。
- 服务上的 `enabled = false` 让该服务即使所属 profile 已启用也保持声明但不启动;
  状态 API 将它报告为 `disabled`。

### 一个服务端承载多个客户端

服务端可以授权多个客户端,每个都有自己的 Noise 公钥与端口白名单:

```toml
config_version = 2

[server]
allow_ports = ["5202-5299"] # 未单独配置白名单的客户端的默认值

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # security-scan:allow documentation example key

[server.clients.laptop]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # security-scan:allow documentation example key
allow_ports = ["5202"] # 可选;默认继承 [server].allow_ports

[server.clients.nas]
public_key = "6Dubgx25MX0g3d4dfpQ46wgNL7wu+ekWxQnv3yuJzWc=" # security-scan:allow documentation example key
allow_ports = ["5210"]
```

`[server.clients.<name>]` 是必填的——服务端没有任何默认客户端身份。每个条目必须有
`public_key`,并可用 `allow_ports` 收窄该客户端的范围。客户端的 Noise 私钥必须是某个被授权
`public_key` 的另一半;一个公钥只能对应一个条目。

线路上的握手是一次 Noise KK:服务端只读取发起方的第一条消息一次,依次尝试
已授权的公钥直到认证成功;命中的条目就是客户端的全部身份,并决定这个会话的端口白名单。

### 服务端入站限制

服务端在它的控制与数据监听器上用内部限制约束未认证的 TCP 入站——这些没有配置键:

- 一条连接从 **accept 起有 5 秒**完成传输选择字节、可选的 Noise 握手和协议 hello。
  在 hello 之前停滞的对端会在截止时间被关闭,因此一条慢连接不会永远占着任务与文件
  描述符;该截止时间以 `DEBUG` 记录。
- 一个服务端的所有 TCP 监听器上最多 **256** 个握手可以处于待定状态,来自同一个
  对端 IP 的最多 **64** 个。超过任一上限的连接会在 accept 时关闭,并以 `WARN`
  每进程只报告一次(之后为 `DEBUG`)。
- mhd(UDP)入站有它自己的限制:每条流 10 秒的加密与 hello 截止时间,以及有界的连接表。

这些是拒绝服务防护边界,不是容量上限:正常部署不会碰到它们。`--check` 与状态 API
不会报告它们,健康的运行也不会为它们增加日志行。

### 从文件或环境变量读取密钥

token 或私钥可以写成 `env:NAME` 或 `file:PATH`,而不是字面值。加载配置(包括
重载)时会解析它;失败信息会点名无法解析的键。相对 `file:` 路径相对于进程
工作目录,文件末尾的一个换行会被去掉。这适用于状态 token
(`[client.status].token`、`[transparent.status].token`)以及每一个 `private_key`。

### 校验配置

`molehill --check <config>` 使用与守护进程相同的解析路径校验配置,并打印生效映射:
身份、服务端 profile(含各 profile 的 `enabled` 状态)、端点、数据加密方式、池宽度,
以及服务与 profile 的对应关系(含各服务生效的 `enabled` 状态)。
密钥总是被遮蔽。**它拒绝的就是启动会拒绝的**:模式标志对应的块不存在(服务端文件上
用 `--client`,反之亦然)、没有可用 `host:port` 的地址(任何监听绑定或拨号端点,包括
`[client.status].bind_addr`)、短于八个字符或含空白的 status token,以及同一服务端上
两个已启用服务声明同一个公网端点(同一传输——同一端口上的 TCP 与 UDP 是两个 socket;
两台不同服务端可以暴露同一端点)。任何拒绝都会以非零状态退出;如果一个文件带多个
模式块,`--server`、`--client`、`--transparent` 照常选定模式。

`molehill --show-config <config>` 打印同一份生效视图供人工检查。`[transparent]` 配置在
内部会下沉为显式的身份、profile 与服务,所以它的生效视图会显示这些生成的名称;认领的
profile 打印 `lanes=<n>`(它的生效车道数:默认每条认领两条,或 `[transparent.data].tunnels`
预算在各认领间平分),而不是转发池的 `tunnels`。

**警告。** `--check` 与 `--show-config` 还会把警告写到 stderr,不改变退出状态或 stdout
视图:`[server]` 的 `allow_ports` 为空或缺失(所有注册都会被策略拒绝)、status token
短于 32 个字符(`molehill --gen-token` 生成 64 个字符)、以及配置文件对 group/other
可读(它可能包含 Noise 私钥与 status token;请用 `chmod 600`)。

### 从 v1.0 迁移到 v1.1

v1.0 的配置 schema 在 v1.1 中移除:没有 `config_version = 2` 的配置会被拒绝,
也没有兼容模式。请改写 v1.0 文件:

- **服务端**:加上 `config_version = 2`;删除 `[server].default_token` 与
  `[server.noise].public_key`;每个客户端加一个 `[server.clients.<name>]` 条目,
  带 `public_key`(原 `[server.noise].public_key`)。
  `[server.noise]` 只保留 `private_key`。
- **客户端**:加上 `config_version = 2`;加一个 `[client.identities.<name>]` 写入你的私钥;
  加一个 `[client.servers.<name>]`,原 `[client.control].default_addr` 写进 `control_addr`,
  写 `identity`,可选的 `data_addr` 取自 `[client.data].default_addr`,`public_key` 取自
  `[client.noise].public_key` 写进 profile 的 `noise.public_key`;每个服务写
  `server = "<名称>"`。客户端级的 `[client.control]`、`[client.data]` 与 `[client.noise]`
  表以及客户端级的 `[client].default_token` 已移除,服务级的 `remote_addr`、`token`、
  `retry_backoff_max` 与 `noise` 覆盖也已移除——把它们挪到所属的服务端 profile。
  有四个键在 v1.1 的客户端里没有落点,**不显式搬过去就会被静默重置**,请逐一映射:
  `[client.data].tunnels` → `[client.servers.<name>].tunnels`,
  `[client.noise].data_enable` → `[client.servers.<name>].noise.data_enable`,
  `[client.control].retry_backoff_max` → `[client.servers.<name>].retry_backoff_max`,
  `[client.control].default_heartbeat_timeout` →
  `[client.servers.<name>].heartbeat_timeout`。其中 `data_enable` 的映射会改变安全性:
  漏搬的旧 `false` 会变成 profile 默认的 `true`,所以旧配置关掉它时请在 profile 上写出
  `data_enable = false`。透明块的 `[transparent.data].tunnels`、
  `[transparent.noise].data_enable` 与 `[transparent.control].retry_backoff_max`
  / `default_heartbeat_timeout` 保持原名与原义。
  `[transparent]` 同样需要 `config_version = 2`,并遵循下面的 token 移除。
- **不存在控制 token。** 控制面没有共享 token:两对 Noise 密钥(客户端的
  `private_key` ↔ 服务端的 `[server.clients.<name>].public_key`,以及服务端的
  `[server.noise].private_key` ↔ 客户端的
  profile `noise.public_key`)就是全部身份,
  `[server.clients.<name>].allow_ports` 就是授权。仍写
  `[client.servers.<name>].token`、`[server.clients.<name>].token` 或
  `previous_token`、`[transparent].default_token` 或
  `[transparent.claims.<name>].token` 的文件会按未知字段被拒绝。
  token 只留给状态 API(`[client.status].token` / `[transparent.status].token`)。

改写后的 v1.1 客户端配置:

```toml
config_version = 2

[client.identities.home]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # security-scan:allow documentation example key

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "home"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # security-scan:allow documentation example key

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
```

对应的服务端:

```toml
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # security-scan:allow documentation example key

[server.clients.home]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # security-scan:allow documentation example key
```

## 部署拓扑：1-N、N-1 与 N-N

配对以边为单位：一个 `[client.servers.<name>]` profile 指向一台服务器，那台服务器
的 `[server.clients.<name>]` 条目授权客户端的 Noise 公钥。三种常见形态的差别只在
于多少条这样的边共享端点。本节重点讲 1-N，也就是一个客户端进程连接多台服务器；
N-1 和 N-N 在末尾简述。

以下各边都是转发 profile(`[client]`)。透明(L3)客户端没有
`[client.servers]` 表:认领默认拨客户端级的服务器,除非
`[transparent.claims.<name>].remote_addr`(可配
`[transparent.claims.<name>.noise]`)选择了另一台。密钥、升级与按边规则同样
适用;它的连接数由[透明(L3)服务](#透明l3服务)里的车道预算决定。

### 1-N：一个客户端，N 台服务器

一个客户端进程持有 N 个 server profile:

```text
一个客户端进程
 ├─ [client.servers.jp]  ── 会话/池 ── 日本服务器
 ├─ [client.servers.eu]  ── 会话/池 ── 欧洲服务器
 └─ [client.servers.us]  ── 会话/池 ── 美国服务器
```

每个服务用 `server = "<名称>"` 只指定一个 profile。profile 拥有自己的控制与数据
端点、身份、池宽度、carrier 偏好、重连与心跳设置，以及 `noise.data_enable`。
非主 profile 没有特殊之处:它的 `carrier` 偏好与主 profile 完全一样——`mhd` 或
`auto` 在编译了该特性时从 mhd 起步，`tcp` 让该 profile 不拨 mhd；
`MOLEHILL_DATA_CARRIER` 则为了测量把整个进程固定到一种载体。

**密钥与名称。** 客户端可以让 N 个 profile 共用同一个
`[client.identities.<name>]`。每台服务器保留自己的 `[server.noise].private_key`，
用一个 `[server.clients.<name>]` 条目授权客户端(`public_key = "<CLIENT_PUBLIC>"`)，
并把本服务器公钥写进对应客户端 profile 的 `noise.public_key`。名称只是本地标签:
服务器可以把自己的条目叫 `office`，而客户端把它的 profile 叫 `edge`；真正授权的是
密钥匹配。要缩小影响范围或独立撤销某一台服务器，就给它单独用一个
`[client.identities.<name>]`；客户端进程数仍然是一个。

**服务与复制。** 要把同一个本地应用发布到多台服务器，就要为每台服务器声明一个
service 块:服务名不同、`local_addr` 相同，各自有自己的 `remote_bind_addr` 和
`server` profile。profile 之间没有自动复制、负载均衡或故障切换。一台服务器故障
只会让它自己的服务进入 `disconnected`，其他 profile 上的服务继续运行。若要多个
服务器共用同一个公网地址，应在它们前面放 DNS、负载均衡器或其他可用性层。

**摘除一台服务器。** 把那个 profile 的 `enabled = false`。它的服务仍然保留在配置
里，因此文档和配置语义还在，但客户端不会为这个 profile 打开会话，并释放它注册的
公网端点。开启热重载时，只修改 `enabled` 会作为这些服务的停止/启动来应用，不重启
客户端实例；改回 `true` 或删掉该键会恢复那些自身 `enabled` 不为 false 的服务。
其他任何 profile 编辑仍然是整体变更并重启客户端，所以维护时应使用 `enabled`，
不要删除 service 块。

**密钥轮换。** 没有控制 token，只有公钥需要分发。轮换客户端密钥时，先用
`molehill --genkey` 生成新密钥对，在每台服务器上把新公钥加进另一个
`[server.clients.<新名称>]` 条目(旧条目仍然有效)，再切换客户端身份——让 profile
引用一个新的 `[client.identities.<name>]`，或替换共用身份里的私钥；确认新会话建立
后，再删掉旧条目。轮换服务器密钥时，生成新密钥对，替换该服务器的
`[server.noise].private_key`，并替换所有拨这台服务器的客户端 profile 里的
`noise.public_key`。服务端和客户端无法同时保留两把 Noise 密钥，所以在这两处修改
之间，连这台服务器的会话会失败。任何 `[server]` 编辑都会重启服务端实例，任何
客户端身份或 profile 密钥编辑都会重启客户端实例：所有 profile 都会重连，所以要
安排维护窗口，而不是靠 `enabled` 做密钥轮换。每台服务器使用单独的客户端身份，
就能一次只轮换一台服务器的授权条目，并让其他边的密钥保持有效，但避不开客户端重启。

**协议升级。** 一个客户端一次只说一种方言。在 1-N 部署里，客户端和全部 N 台服务器
必须运行同一种方言(当前是 v6.2；v6.1，包括 v1.1.0，以及 v6.0，包括 v1.0.0，两个
方向都会被拒绝)。没有混合版本服务路径:在一个窗口内升级服务器和客户端，确认每个
二进制报告同一构建版本(`molehill --version`)，并且(若客户端启用了状态 API)
`/status` 报告 `protocol_version` 为 `6.2`，然后确认各个 profile 重新连上。

**资源。** 每个活跃会话会建立自己的固定隧道池。默认 `tunnels = 4` 时，N 个不共享
会话的活跃转发 profile 意味着客户端上有 N 条控制连接和 4N 条配置的载体连接，另外
还有文件描述符与 NAT 映射。carrier 交接在混比收敛期间最多可让每个池持有两条备用
隧道，所以最坏情况下要按最多 6N 条存活载体连接来预算。十台服务器都采用默认值时，
就是十条会话、四十条配置的载体连接，外加最多二十条临时备用隧道。小服务可以调低
每个 profile 的 `tunnels`；只有确实属于同一台服务器且同一会话的服务才共享一个
profile。每台服务器上，`[server.data].max_tunnels` 统计该服务器面向所有客户端的
每一条多路复用隧道和每一条透明车道，包括交接备用隧道。

**校验与可见性。** 在客户端和每台服务器上运行 `molehill --check <config>`：它只校验本地
语法与引用，无法知道远端服务器是否列了这个客户端公钥、是否允许该端口、是否说同一种
方言；这些要到第一次连接才会暴露。服务端 INFO 日志的控制会话、服务注册与控制通道
行写出匹配到的授权条目(`client=<server.clients 名称>`)；具体哪些行携带该字段见
[日志](#日志)。客户端 `/status` 列出每个已配置
服务的 profile、会话端点与启用状态，每条会话的连接状态与计数，以及每个池的载体、
隧道和字节数。`connected: false` 表示这次探测没有收到会话回答；具体原因在客户端
日志里。

### N-1：N 个客户端，一台服务器

一台服务器给 N 个客户端各自一个 `[server.clients.<name>]` 条目(公钥，可选
`allow_ports`)来授权它们。每个客户端有自己的 profile 和服务，用同一把服务器公钥
拨同一个控制端点。会话与服务按客户端隔离；服务器权限按条目生效，而
`[server.data].max_tunnels` 是全服务器共享的。服务端 INFO 日志里的 `client=` 标签
用来区分客户端；删掉一个条目就只撤销那一个客户端。

### N-N：N 个客户端，N 台服务器

每个客户端可以包含指向任意服务器子集的 profile，每台服务器列出拨它的那些客户端
公钥。配对仍然以边为单位:没有全局注册表或自动服务发现，每条边的两端都要配置。
同一套密钥归属、服务复制、`enabled` 摘除、轮换、升级与资源规则都按边生效；成本与
需要轮换的密钥数量随边数增长。大规模网状部署应使用外部配置管理与清单工具来维护
服务器列表和公钥。

## 选择配置(决策树)

第一个选择是模式:`[client]` 转发到本地应用,`[transparent]` 则自己拥有公网地址
(见[透明(L3)服务](#透明l3服务))——这是关于**进程**的选择,不是关于某个服务的,
所以它排在下面所有内容之前。

默认配置——`tunnels = 4` 的固定多路复用连接池、Noise 控制通道(必需),以及先试
mhd、建立不起来再回退 TCP 的数据面——对绝大多数人是正确的起点。只有树上有明确分支时才偏离;每次只改一项,
并在**你自己的路径上**测量结果:已发布的运行、它们的数字以及如何复现,见
[基准测试](benchmarks.zh.md)。本页负责的是**每个设置做了什么**:

```mermaid
flowchart TD
    A["起点:默认配置<br/>tunnels=4、<br/>控制通道 Noise(必需)"] --> B{"该服务的载荷自带加密吗?<br/>(TLS、SSH、WireGuard)"}
    B -- 是 --> C["该服务:data_enable = false<br/>- 更省,且防护不减"]
    B -- 否 --> D{"并发访客连接很多?"}
    C --> D
    D -- "> 224 并发" --> G["tunnels = 8 或更高<br/>(448 条通道)"]
    D -- 一般 --> H["保持 tunnels = 4"]
    G --> I{"路径质量?"}
    H --> I
    I -- "高纯延迟 + UDP 游戏<br/>(100ms+ RTT)" --> J["用 MOLEHILL_DATA_CARRIER<br/>分别测 mhd 与 TCP"]
    I -- 其他 --> Z["完成——按需按服务端 profile 调整:<br/>[client.servers.*] 覆盖"]
    J --> Z
```

### 每个选择的花费(你交换的是什么)

| 决策 | 选项 | 你放弃 / 得到什么 |
|---|---|---|
| `tunnels` | `1` | 所有流量共用一条隧道:没有跨流聚合,且所有流共享该隧道的丢包与背压 |
| `tunnels` | `4`(默认) | 聚合多条并发连接(每条隧道 56 条,共 224 条数据通道),并在隧道之间隔离队头阻塞;单条连接只是某条隧道上的一条流 |
| `tunnels` | `8+` | 更多并行隧道(更多 NAT 映射)与按比例更高的连接上限(8 条 = 448 条数据通道) |
| `carrier` | `"auto"`（默认） | 数据面先拨 mhd,会话建立不起来时回退 TCP,因为哪一种能用是网络的性质而不是部署的性质。`MOLEHILL_DATA_CARRIER` 可以为测量强制其一,并让类策略退位。回退说的是**能否建立**,不是**谁更快**;哪条 carrier 赢取决于路径(见[基准测试](benchmarks.zh.md#同一张对比表在这棵树上2026-12-07))。只服务 bulk 的会话会把池移到内核载体,同时留一条数据报隧道保温;同时承载两类的会话按各自承载量重新分配池,并带阻尼:目标必须先保持一段时间池才调整,一次调整完成后还要等冷却期(见[内部原理](./internals.md#the-tunnel-pool)与[基准测试](benchmarks.zh.md#mhd-在哪里赢在哪里输2026-11-19);后者逐行标明条件加在哪条腿上)。类策略为新流选路,并且不会移除仍在承载流量的隧道。默认开启的**投递守卫**处理「活着但投递很差」的隧道——连续三个一秒窗口里,投递给它的量低于对端交给它的 60%,或重传至少 4% 且投递低于 90%——把该端点的 carrier 决策移到 TCP 并交接一条隧道,每个冷却期最多一次(见[内部原理](./internals.md#the-tunnel-pool))。另外,一条已证明自己是 bulk 的访客连接会在帧边界被**搬到另一条载体**:连续一秒承载满四兆字节后,两端停下、组精确排空、同一访客连接重新配对,后端连接保留。被拒绝的提议不改变运行中连接及其正常收尾行为,并每隔 1 秒重试一次(最多共 20 次提议),让已证明为 bulk 的连接在池长出目标载体隧道后仍能迁过去。该搬移默认开启,在干净路径上每承载 bit 带来 44% 吞吐与 29% CPU 的收益(见[基准测试](benchmarks.zh.md#让一条活着的流搬到另一条载体上2026-12-08本模型));在服务端和客户端两端设 `MOLEHILL_STREAM_MIGRATION=0` 可关闭这个逐连接搬移(池的 carrier 混比仍由类策略决定),它适用于丢包发生在**访客**侧而不是载体侧的路径,也是该搬移唯一不赢的条件。在会吞掉大部分数据报的路径上,把 `MOLEHILL_DATA_CARRIER=tcp` 钉住是明确的答案;自动路径是给同时承载两类流量的部署用的 |
| `carrier` | `"mhd"` | 从数据报载体起步,会话建立不起来时仍回退到 TCP;类策略与排空点搬移仍然生效,所以 bulk 流量仍可能移到内核载体。强制 `MOLEHILL_DATA_CARRIER` 仍然优先 |
| `carrier` | `"tcp"` | 对该服务器永不拨 mhd:会话从 TCP 起步,类策略不会增加数据报备用隧道,向 mhd 的搬移也会被拒绝。强制 `MOLEHILL_DATA_CARRIER` 仍然优先 |
| `data_enable` | `false` | 数据通道走明文;每字节开销最低。控制通道仍为 KK |
| `data_enable` | `true`(转发客户端默认) | 每条数据与 lane 通道都受保护:TCP 隧道各做一次 KK 握手,mhd 流用其车道握手派生的密钥密封,所以只有车道的首条流付那次握手。CPU 成本是每字节的 AEAD;车道的首条流之后,新开流不增加往返 |
| 池的建立 | (没有对应的键) | 池的 `tunnels` 条连接在会话启动时拨出,而不是在第一个访客到来时:请求时不需要付建池代价,成本是 `tunnels` 条空闲连接 |
| `max_udp_workers` | 2(默认) | 仅 UDP:服务 worker 集合的上限。只启动一条数据通道,仅在服务端请求(队列压力)时增长,空闲 worker 会退休;不同访客分片到存活 worker 上,单个访客绝不被拆开。它不提高报文上限:每个服务的上限接近 **1 Gbit/s**,与 worker 数无关(1 / 2 / 4 个 worker 时为 1.14 / 1.00 / 0.98 Gbit/s;单读者就是瓶颈——见[基准测试](benchmarks.zh.md#udp-队列问题仅-molehill-的诊断)) |

各选项的**实测代价**——这些取舍所依据的数字及其来源——见
[基准测试](benchmarks.zh.md#每个配置选择的代价逐项实测)。v1.1.0 发布 sweep 与
其按腿打印的表见[基准测试](benchmarks.zh.md#产品目前相对-peers-的位置2026-12-29本模型)。

验证选择时，使用你关心的指标：延迟用 `ping` / 游戏手感,原始吞吐用暴露端口的
`iperf3`,真实流量看暴露服务的行为。要在自己的硬件上比较两套配置或两个构建,
命令见[基准测试](benchmarks.zh.md#自己复现)。

完整配置规范：

这一段是参考,不是单个可运行文件:一个进程只运行一种模式,所以请拆成
`server.toml` 与 `client.toml`([部署示例](./deployment.zh.md#完整示例)就是这样),
或者在一个文件同时带两个块时传 `--server` / `--client`——两个块都在又不带标志的
文件会因为没有单一模式而被拒绝。

客户端可以声明**零个服务**:完全省略 `[client.services.<name>]`(或写一个空的
`[client.services]` 表),它就是一份不注册任何服务的有效客户端配置。这也是删掉最后一个
服务后、可通过热重载到达的状态。

```toml
config_version = 2 # 必填。schema 版本;v1.0 配置会被拒绝

[client.identities.host] # 每台客户端主机一个命名的 Noise 身份
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # 必填。客户端私钥,base64 32 字节

[client.servers.edge] # 命名的服务端 profile:一条控制会话与一个数据池
control_addr = "example.com:2333" # 必填。服务端的控制端点
# data_addr = "example.com:2343" # 可选。数据面端点;默认等于 control_addr。mhd 会话用 UDP 拨该地址,所以 TCP 控制通道与 mhd 数据面可以共用一个端口(协议不同互不冲突)
identity = "host" # 必填。该 profile 用作拨号身份的那个 `[client.identities.<name>]` 条目;它的 `private_key` 就是服务端按 `public_key` 授权的客户端身份
# enabled = true # 可选。`false` 让该 profile 的服务保持声明但不启动它们与会话。只改这个开关会在热重载时实时应用
# tunnels = 4 # 可选。该会话唯一隧道池的宽度:本 profile 上所有服务共享的载体连接数。一次 carrier 交接最多可持有两条备用隧道。默认:4。必须 `>= 1`;大于 64 的值会被收敛到 64
# retry_backoff_max = 30 # 可选。重连退避的上限,而非固定间隔:延迟按 3 倍增长并带抖动,最高不超过该值(抖动会让单次睡眠最长达到该上限的两倍)。不设置 = 自适应:随着连续失败次数增长依次为 1、2、4、8、16、32、60 秒
# heartbeat_timeout = 65 # 可选。应用层心跳超时。不设置(默认)时由服务端在会话确认里声明的节奏推导:`max(10 秒, 2 × server.control.heartbeat_interval + 5 秒)`。低于该下限的取值会在会话连接时被拒绝,作为该会话的致命错误;设为 0 禁用检测
# carrier = "auto" # 可选。"auto"(默认)保持实测策略,"mhd" 从数据报载体起步并仍可回退,"tcp" 对该服务端永不拨 mhd

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # 必填:KK 握手是固定的。服务端公钥,base64 32 字节
noise.data_enable = true # 可选。加密该 profile 的数据通道(隧道与 lane)。默认:true;控制通道恒为 Noise

[client.services.service1] # 转发服务,属于 "edge" profile
protocol = "tcp" # 可选。需要转发的协议。可选值:["tcp", "udp"]。默认:"tcp"。必须自己拥有公网 ip:port 的服务根本不是转发服务:它属于 `[transparent]` 表,那是一种独立的运行模式——见下方「透明(L3)服务」
server = "edge" # 必填。本服务所属的 `[client.servers.<name>]` profile
# enabled = true # 可选。`false` 让该服务即使所属 profile 已启用也保持声明但不启动
local_addr = "127.0.0.1:1081" # 必填。需要被转发的本地服务地址;它是被拨号的一方,必须是 host:port,没有可用端口的取值会在加载配置时被拒绝
remote_bind_addr = "0.0.0.0:8081" # 必填。该服务在服务端暴露的公网地址。必须被服务端的 `allow_ports` 覆盖。同一服务端上两个已启用的服务不能以同一协议暴露同一个 ip:port——加载器会拒绝(与 `--check` 一致)

[client.services.service2]
protocol = "udp"
server = "edge"
local_addr = "127.0.0.1:1082"
remote_bind_addr = "0.0.0.0:8082"
max_udp_workers = 2 # 可选。仅 UDP:该服务 worker 集合的上限(1..=64)。客户端只启动一条数据通道,仅在服务端请求时增长到该值;空闲 worker 会退休。默认:2
udp_buffer_size = 2048 # 可选。UDP 接收缓冲区,单位字节。默认:2048,最大 65535

[server]
allow_ports = ["6000-6999", "8080"] # 启用动态注册的必填项。为空或缺失:拒绝所有注册(且 `molehill --check` 会给出警告)。请求的端口只要被某个条目包含就会被放行(单个端口,或覆盖它的范围——1024 以下的特权端口同样如此)

[server.control]
bind_addr = "0.0.0.0:2333" # 必填。服务端监听客户端连接的地址。通常只需改端口
heartbeat_interval = 30 # 可选。两次应用层心跳之间的间隔。不设置 = 自适应:最多 8 条会话为 30 秒,最多 32 条为 60 秒,更多为 120 秒。设为 0 禁用心跳

[server.data]
# bind_addr = "0.0.0.0:2343" # 可选。数据面监听地址;默认为 `server.control.bind_addr`。mhd UDP 监听也在第一条 `mhd` 注册到达时绑定到这里——默认地址下,TCP 控制与 UDP mhd 共用一个端口(协议不同互不冲突)
# max_tunnels = 0 # 可选。服务端全局的存活承载连接阀门:每个客户端的每条多路复用隧道与每条透明 lane 都计入。不设置 = 由进程的打开文件上限推导;0 = 不限。超过上限的连接会被带类型地拒绝并写明上限,会话继续运行

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # example key # security-scan:allow documentation example key

[server.clients.host] # 必填:每个被授权客户端一个条目,按它的 Noise 公钥。这条条目就是客户端的全部身份——没有 token
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # example key # security-scan:allow documentation example key

[server.transparent]
tun = "molehill0" # 可选。服务端的 TUN 设备。默认:Linux 与 Windows 为 molehill0,macOS 为 auto(自动选择空闲 utunN)。Linux 上设备缺失时由守护进程创建,已存在则原样使用;macOS/Windows 上由守护进程创建,运维方负责路由/转发
```

## 动态服务注册

不再有 `[server.services.*]` 块。生命周期如下:

1. 客户端用它的 Noise 密钥对鉴权;服务端把客户端的静态密钥匹配到某个
   `[server.clients.<name>]` 条目。这条条目就是全部授权:未授权的密钥会握手失败,
   而命中的条目的 `allow_ports`(或服务端默认值)决定这个会话的范围。
2. 对每个配置的服务,客户端发送 `RegisterService` 消息:名称、
   `protocol`(tcp/udp)、`remote_bind_addr`、将要使用的数据面
   `carrier`(tcp/mhd——`mhd` carrier 会触发服务端懒绑定 UDP 监听)与
   UDP 缓冲大小。通道数不在消息里:客户端打开自己配置的通道(TCP 每个访客
   一条,UDP 为 `max_udp_workers` 条,透明认领为该 carrier 分给它的车道数——
   长生命周期连接),服务端在访客到达或某条通道结束时再要一条。
3. 服务端校验:
   - **白名单**:请求的端口必须被 `allow_ports` 覆盖;为空/缺失的
     `allow_ports` 会拒绝*每一次*注册(这也是完全禁用该特性的方式);
   - **特权端口**:没有单独规则——白名单条目(单个端口或范围)同样
     放行其中的 1024 以下端口。绑定它们仍会失败,除非服务端具备操作系统
     特权(root,或调低
     `net.ipv4.ip_unprivileged_port_start`);所以服务端确有特权时,
     建议把要暴露的特权端口逐个列出;
   - **冲突**:端口已被占用时,注册失败并返回 `Port already in use`。
4. 成功时服务端立即绑定该端口并开始转发。

被拒绝对该服务的本次运行是永久性的:客户端记录服务端返回的具体原因并
放弃,直到你修复配置或重启。名字只用来标注服务端的日志行——服务端按会话
与 id 标识服务,所以两个客户端可以注册同一个名字;重启的客户端重新注册时
会干净地接管。

## 多路复用(`multiplex` 特性)

`multiplex` 特性是默认特性集的一部分。注册的转发服务跑在所属会话的**固定隧道池**上
(服务端 profile 的 `tunnels`,默认 4),该 profile 上的每个服务共享它,它承载的每条数据通道都变成其中
一条隧道内的一条流——TCP 隧道上是 yamux 流,mhd lane 上是 mhd 自己的流。这消除了每条连接的握手延迟
(TCP 连接,以及 `noise` 下的 Noise 握手),并在大量并发访客下大幅减少
FD 占用。形态不是键:转发服务永远走多路复用(没有 `mode` 可写),
而[透明认领](#透明l3服务)永远不走。

- 决定权只在客户端;服务端按连接自动适配。
- 每条隧道的缓冲由内部固定默认值约束(32 MiB yamux 接收窗口、64 条流):
  丢包积压有界;这两个值固定是因为 yamux 将两者耦合(见 internals.md)。池的
  *放置*上限是每条隧道 56 条流,比引擎上限低八条,以免在引擎自己的上限处被拒绝;
  下面的容量按这个上限计算。
- **池在会话启动时建立并固定。** 全部 `tunnels` 条连接在会话激活时就拨出,
  因此第一个访客不需要付建池代价(这笔成本在它到来之前就已支付),而一个部署
  提供的容量不取决于它一分钟前恰好在做什么。池永远不会为负载调整大小,空闲
  隧道也永远不会被回收。carrier 交接在混比收敛期间最多可持有两条备用隧道;
  占比过高的 carrier 一旦有隧道空闲就归还,因此池的存活数最多可比配置宽度
  多两条。
- **修复是唯一的例外**,而且它不是增长:死亡的隧道会被替换,直到重新满足条数,
  因此单次故障不会永久缩小一个部署。*不*被修复的是配置宽度本身——要提高容量
  就得提高 `tunnels` 并重启客户端,这正是重点:容量是配置决策,不是运行时决策。
  这是一次 profile 修改,所以它会重启客户端实例,而不是通过热重载生效;新池在那次
  重启时拨出。
- `tunnels = N` 是会话的池持有多少条 carrier 连接。独立 TCP 流隔离队头阻塞
  (丢段只停滞自己的隧道),并可超越单条流的拥塞窗口聚合吞吐。这种聚合发生在
  **多条并发连接**之间:一条连接只是某条隧道上的一条流——配对时条带宽度固定为 1,
  只有仅用于基准的 `MOLEHILL_STRIPE_COUNT` 会让组起步更宽——所以单条流用不到
  多条隧道的容量。某条隧道死亡时,
  开启请求会透明地落到存活隧道,修复 tick 会拨一条替代。默认:4。`1` 去掉了
  跨隧道聚合,因此所有流共享一条隧道的丢包与背压。定容所依据的实测见
  [基准测试](benchmarks.zh.md#每个配置选择的代价逐项实测)。
- **负载超过池时**发生的是分担,不是增长:流会摊到现有的隧道上,每条隧道最多
  56 条,而当所有隧道都到该上限时到来的访客会短暂等待某条流退出,若没有流
  退出就被拒绝。按你预期的并发量为 `tunnels` 定容;定容所依据的实测见
  [基准测试](benchmarks.zh.md#每个配置选择的代价逐项实测)。
  **容量是每个会话/profile `tunnels × 56` 条并发数据通道**,由该 profile 上的
  所有服务共享,没有逐服务配额:默认四条隧道是 **224** 条,八条是 **448** 条——
  不是 512,因为放置上限是 56 而不是引擎的 64。一个繁忙的服务可以吃满整个池;
  服务需要独立容量时,增加 profile(以及一台服务器)。
  客户端的 `/status` 会报告每个池的配置大小与存活大小以及流利用率
  (`actual.streams`、`busiest_streams`),这是访客被拒之前发现池接近上限的途径
  (见[状态 API](#状态-api))。
- **数据面会选择 carrier。** 它先拨 mhd(特性 `mhd`,属于默认特性集),
  会话建立不起来时回退到 TCP——因为哪一种能用取决于两端之间的网络:UDP 可能被封、
  被整形,也可能今天通明天不通。回退会以 `INFO` 播报一次;它会记住 60 秒,
  之后第一条新开的通道、新建的池或一次存量池修复拨号会再次尝试 mhd。回退决定的是**新通道**拨哪条载体;
  已建立的连接在类策略改变混比时留在原隧道上,只有单独的排空点搬移会改变它的
  载体(见[内部原理](./internals.md))。
  想把两条路径**分开测量**,或复现一个
  必须走 TCP 的测试,用 `MOLEHILL_DATA_CARRIER=tcp|mhd` 强制其一——它同时关闭
  回退。两条路径的实测对比见[基准测试](benchmarks.zh.md#每个配置选择的代价逐项实测)。
  加密开启时,mhd 车道的首条流运行 Noise KK 握手,后续流从车道根派生密钥。
  TCP 车道仍用 yamux 流承载数据通道;mhd 车道承载自己的原生流,因此 `tunnels`
  对两者都是池宽度。
  服务端在第一条声明 `mhd` carrier 的注册到达时才打开 UDP 监听——绑定失败
  会变成精确的注册拒绝;没有 mhd 客户端的服务端永远不会打开 UDP socket。
  监听绑定在数据地址上(`[server.data].bind_addr`,默认 = 控制地址),每个
  会话像 TCP 隧道一样用控制会话的 nonce 认证。如果两端都不设置数据地址,**TCP 控制
  与 UDP mhd 就共用一个端口号**:TCP 和 UDP 是不同协议,两个 socket 绑定同一端口
  不会冲突(记得在防火墙/NAT 里同时放行两种协议)。
- 编译时去掉该特性后，配置里出现 `[server.data]` 会被作为未知键拒绝
  （`deny_unknown_fields`）。删掉这张表之后，每条数据通道都是自己的一条连接。

**分开绑定数据面。** 默认情况下两个平面都使用服务端 profile 的 `control_addr`。要把数据面放到独立端口,
两端都要设置:

```toml
# server.toml
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.data]
bind_addr = "0.0.0.0:2343"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # example key # security-scan:allow documentation example key

[server.clients.echo]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # example key # security-scan:allow documentation example key
```

```toml
# client.toml
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # example key # security-scan:allow documentation example key

[client.servers.edge]
control_addr = "server.example.com:2333"
data_addr = "server.example.com:2343"
identity = "host"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # example key # security-scan:allow documentation example key
noise.data_enable = true # 可选。加密该 profile 的数据通道(隧道与 lane)。默认:true;控制通道恒为 Noise

[client.services.echo]
server = "edge"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:5202"
```

服务端会在 `[server.data].bind_addr` 上再绑一个 TCP 监听,并在第一条 mhd 注册
到达时打开该地址的 mhd UDP socket;这个端口要同时放行 **TCP 与 UDP**。profile 的
`data_addr` 就是它名下服务的数据面连接地址;不写即等于 `control_addr`。

**服务端 profile 拥有覆盖。** `[client.servers.<name>]` profile 是会话与池的单位:
它的 `control_addr` 与 `data_addr`、`identity`、`tunnels`、`retry_backoff_max`、
`heartbeat_timeout`、`carrier` 与 `noise.data_enable` 作用于所有用
`server = "<name>"` 指定它的服务。服务不能覆盖其中任何一项;要让某个服务用不同的
设置,就给它另一个 profile。心跳不是按服务的旋钮:一条会话只有一个计时器,由
profile 的 `heartbeat_timeout` 或服务端声明的节奏推导。

**多服务端。** 服务用 `server = "<name>"` 命名一个 `[client.servers.<name>]`
profile;profile 拥有自己的 `control_addr`、可选的 `data_addr`(默认等于
`control_addr`)、身份、池宽度、重连/心跳策略与 carrier 偏好;因此同一个客户端可以
把服务分散到多个服务端,也可以把某个服务端的数据监听放到独立地址。每个服务端都按
Noise 公钥授权客户端:profile 的 `identity` 给出的静态密钥必须是该服务端某个
`[server.clients.<name>].public_key` 的另一半,而该条目的 `allow_ports`(或服务端
自己的白名单)必须覆盖注册在它上面的服务。客户端按各个服务端声明的节奏分别推导
该会话的心跳超时,因此节奏不同的服务端可以共存。每个 profile 的 `identity` 引用一个
`[client.identities.<name>]` 条目,其中携带私钥。

一个客户端连接 N 台服务器的运维配方——服务复制、摘除、密钥轮换、升级与容量——
见[部署拓扑](#部署拓扑1-nn-1-与-n-n)。

线级设计——隧道升级、每流分帧与窗口,以及池化流为何需要 SYN 启动——
见[内部原理](./internals.md)。

## 透明(L3)服务

透明(L3)客户端把公网 `ip:port` 交给**客户端**拥有,而不是让服务端绑定它。
客户端的宿主机在自己的 TUN 设备上承载所声明的地址,服务端把整个 IP 包路由进隧道,
由客户端自己的内核应答访客——因此后端看到访客的真实源地址,TCP 保持端到端语义,
服务端也不为该连接持有任何 socket 或按流的状态。

它是**独立的运行模式,有独立的配置模型**:一张 `[transparent]` 表(和所有配置一样,
顶部要有 `config_version = 2`),用
`molehill <配置> --transparent` 启动(也可以不带参数,因为这张表本身就说明了这个
进程是什么)。这套模型保留用户可见的形状——`control`、`data`、`noise`、`status`、
`claims`——并在内部下沉为转发客户端手写的那种显式的身份、服务端
profile 与服务(这正是 `--check`/`--show-config` 对它显示的)。它的每个服务都是对一个
公网地址的**认领**,所以没有 `protocol` 键去
切换条目的性质,转发服务会用到的键在 schema 里根本没有位置:`local_addr`、`nodelay`
与仅限 UDP 的那些键是**写不出来**,而不是写出来再被拒绝。`[client.services.<name>]`
里的 `protocol = "transparent"` 会被拒绝并指向这里;同时写了 `[client]` 与
`[transparent]` 的文件没有唯一的运行模式,除非用 `--client` 或
`--transparent` 指定其一,否则会被拒绝——既转发又认领的机器跑**两个进程**,
这也正是让 `CAP_NET_ADMIN` 不落到不需要它的那个进程上的办法。

它支持 **Linux 与 macOS**,**Linux、macOS 或 Windows 服务端**都可以提供;
Windows **不能做客户端**:它的协议栈没有源地址策略路由,应用发出的回包回不到
隧道,因此 Windows 上的 `[transparent]` 客户端配置会在解析时被拒绝,并给出
WSL2 的指引。`transparent` 特性属于默认特性集。不支持的平台、或在不含该特性
的构建里,都会在解析配置时被拒绝并说明原因与可用方案。

设备生命周期按平台分工,守护进程只负责设备,以及客户端上的认领地址。Linux 上
设备缺失时由守护进程创建持久 TUN,已存在则原样使用;客户端上它还会把尚未配置的
认领地址配上去。路由、策略规则与转发开关仍归运维方,进程需要
`CAP_NET_ADMIN`。macOS 上守护进程创建临时的 `utunN`,并在客户端把所声明的
`/32` 或 `/128` 配到它上面,运维方负责 pf 规则与路由,进程需要 root。Windows 上守护进程
创建 Wintun 适配器,运维方负责路由、转发与防火墙规则,进程需要管理员权限与放在
二进制旁边的 `wintun.dll`。IPv4 与 IPv6 都承载:解析器支持 IPv6 基础头、常见
扩展头链(含分片)和 TCP/UDP 端口;ICMPv6 与 ESP 只按地址路由。IPv6 jumbogram
不承载(按 malformed 拒绝),解析器不认识的扩展头之后的传输头也按地址路由。
版本既不是 4 也不是 6 的包会被丢弃并计数。

**是否提供 L3，由服务端运维方决定。** 在服务端,`[server.transparent]` 这张表
就是开关:没有它,认领会在看任何设备之前被策略拒绝,所以客户端永远不可能成为
"让服务端去打开设备、向内核索要相应权限"的原因。只转发
`tcp`/`udp` 的服务端因此完全不需要这项能力。启用 L3 不会改变控制通道:它仍是 KK。
L3 车道遵循 `[transparent.noise].data_enable`,默认值为 `false`;每条认领可以在
`[transparent.claims.<name>.noise]` 下覆盖它。服务端接受每个客户端声明的模式;
`[server.noise]` 不会强制认领的车道走明文。

**守护进程只创建设备,以及客户端上的认领地址。** 它不在任何平台安装路由、策略
规则或防火墙规则:Linux 上它创建缺失的 TUN 设备并校验运维方配置的状态。已存在的
设备原样使用,所以想指定 MTU 就先自己创建;客户端上已经配好的认领地址也不会被
改动。macOS 创建 utun 并在客户端配置认领地址,Windows 服务端创建 Wintun 适配器。
退出时保留这些状态。它们之外的一切仍归运维方,三个平台一致:服务端的转发与每条
认领的路由、客户端的策略规则与表路由、macOS 的 pf 规则、Windows 的路由与防火墙
规则。[部署文档](./deployment.zh.md#透明l3服务)里有完整配方。

| 键 | 含义 |
|---|---|
| `[transparent]` | **模式本身**:这张表让进程成为 L3 客户端,客户端级的那一半也在这里(`tun`、`control`、`data`、`noise`);配置顶部还需要 `config_version = 2` |
| `[transparent.status]` | 可选的只读状态 API,形态与 `[client.status]` 相同:`bind_addr`(一个 `host:port`)与 `token`——一段不含空白、至少 8 个字符的文本;`--check` 在少于 32 个字符时警告,`molehill --gen-token` 生成 64 个字符 |
| `[transparent.claims.<name>]` | 一个被认领的公网地址。名称标识该认领(显示在日志中) |
| `[transparent.claims.<name>].remote_bind_addr` | 客户端**声明拥有**的公网 `ip:port`。端口必须被服务端的 `allow_ports` 覆盖——认领和别的注册一样;地址必须是客户端本地的(配方会把它配到 TUN 设备上)。IPv4 写 `10.99.0.1:8443`,IPv6 写 `[2001:db8::1]:8443` |
| `[transparent].tun` | 客户端连接的 TUN 设备。默认:Linux 与 Windows 为 `molehill0`,macOS 为 `auto`(自动选择一个空闲 `utunN`) |
| `[transparent.data].tunnels` | **车道预算**:这个客户端为它所有认领一共持有多少条载体连接,在认领之间平分。一条车道**就是**一条连接(认领永远不做多路复用),且每条认领至少保留一条。默认:**每条认领两条**——一个实测的拐点,代价写在表下。低于认领数的预算会被拒绝并给出该写入的条数;上限 1024 条/客户端,默认值同样受它约束——超过 512 条认领而不写预算会被拒绝。平分只是车道的**起点**:承载的流比车道更多的认领,会从还有空闲车道的认领那里借走一条(但绝不借走最后一条),也就是说预算是「存在多少条连接」的决定者,而谁持有它们由流量决定。认领数的非整数倍预算会剩下除不尽的部分不被分配——分配器重新分配各认领的份额,不会去花除法剩下的余数;想让每条车道都用上,就把预算写成认领数的整数倍 |
| `[server.transparent]` | **开关**:这张表存在,服务端才会提供 L3。缺失时,每一次认领都会在看任何设备之前被策略拒绝 |
| `[server.transparent].tun` | 服务端连接的 TUN 设备。默认:Linux 与 Windows 为 `molehill0`,macOS 为 `auto`(自动选择一个空闲 `utunN`) |

按认领的键与转发服务一一对应:`remote_addr`、`retry_backoff_max` 与
`noise`。`[transparent.noise]` 携带 KK 密钥对(它在线上就是客户端的全部身份)与
lane 的开关:

`remote_addr` 覆盖该认领的控制通道与数据面所用的
`[transparent.control].default_addr`;没有它的认领把车道发往
`[transparent.data].default_addr`(若设置),否则发往控制端点。

- **控制通道永远是 KK。** 它发布的会话 nonce 是每条 lane 认证所用的凭证,明文
  控制段等于把该凭证交给路径上的所有人。密钥写在 `[transparent.noise]`,必填。
- **lane 默认明文。** lane 承载的是访客自己的 IP 包——访客的 TLS 是端到端的保护,
  逐包加密花费的是被承载流量没有要求的 CPU。`data_enable = true` 用同一对密钥
  打开 lane 加密。
- 认领可以用 `[transparent.claims.<name>.noise]` 覆盖密钥对或开关;未设置的字段
  继承 `[transparent.noise]`。
- 没有拨号代理键。

设备名写在 `[transparent].tun`。

认领没有 carrier 键。每条车道跑在数据面拨到的任何载体上
(mhd,回退 TCP),载体的会话**就是**数据通道,其上没有多路复用器。认领真正要选的是它
拿到几条车道(`[transparent.data].tunnels`)。认领永远不做多路复用:它的车道就是它的载体连接,其吞吐是这些连接之和。
与池中一条流的实测对比见
[基准测试](./benchmarks.zh.md#透明-l3-的线上开销问题验收-harness)。

`[transparent.data]` 只接受 `default_addr`、`tunnels` 与 `lend`(默认 `true`)三个键:某条认领的空闲车道是否可以借给「流比车道多」的同级认领。`lend = false` 即把平分
结果固定下来;这个机制值不值取决于路径的瓶颈在哪(见[基准页](./benchmarks.zh.md))。条数
在这里的含义也不同:转发服务的 `tunnels` 是池的宽度,而认领的是一份连接预算,因为这里
没有池;每条认领分到的份额是 `tunnels / 认领数`,且永不低于一条。

**`tun` 是接口名,不是展示标签。** Linux 上守护进程创建或连接的正是这个名字,
运维方的每条路由/规则也必须用它;macOS 上 `auto` 会解析成一个空闲的 `utunN`
(会打进日志,所以静态 pf 规则要写明确的 `utunN`);Windows 上它是 Wintun 适配器
的名字。服务端与客户端各有一份,不必相同。

**这份预算的缺省值是每条认领两条车道。** 认领的数据路径
是按车道串行的(一个设备读取者、一个注入者),所以繁忙认领的吞吐跟着车道数走,而它给
「所有认领共享的那个读取者」施加的压力也一样。更多车道会抬高 bulk 天花板,却也可能
吃掉交互流的 SLO 余量;注明日期、并说明量于 v0.11.0 之前二进制的实测见
[基准测试](./benchmarks.zh.md#l3-数据面瓶颈在哪2026-10-10本模型)。代价按连接数计:
`车道数 × 认领数` 个 socket,每条车道再占服务端 `[server.data].max_tunnels`
全局阀门的一个槽位(不设置时由进程的打开文件上限推导;0 = 不限)。只承载
**单条**流的认领从多出的车道里得不到任何东西,所以服务很多认领、或每条认领
只有一条连接的客户端应当写出 `tunnels`
以少付一些。**升级提示:** 这个缺省值原本是每条认领一条车道,想保留那种行为的部署
把 `tunnels` 写成等于认领数即可。

`tunnels = 4` 配两条认领时每条分到两条连接;`tunnels = 1` 配两条认领会被拒绝,并在
信息里给出应当写入 `2`。认领的内部流会摊在它的车道上(每条流按五元组哈希落在一条
车道上),所以承载大量并发连接的认领想要超过一条连接的吞吐,靠的就是更多车道。

### 运维方需要准备什么

平台决定哪一半属于运维方:

| | Linux | macOS | Windows(仅服务端) |
|---|---|---|---|
| 设备 | 设备缺失时由守护进程创建持久 TUN;想指定 MTU 就先自行创建 | 守护进程创建 `utunN` | 守护进程创建 Wintun 适配器 |
| 所声明地址 | 设备上还没有该地址时由守护进程配置 `/32` 或 `/128` | 守护进程配置每个 `/32`/`/128` | 不配置地址,只做路由 |
| 路由 | 运维方(`ip route`/`ip rule`) | 运维方(`route` + pf) | 运维方(`New-NetRoute`) |
| 权限 | `CAP_NET_ADMIN` | root | 管理员 + `wintun.dll` |
| 校验 | 设备、地址、`rp_filter`、`ip_forward` | 守护进程创建设备/地址;pf 与路由归运维方 | 守护进程创建设备;路由/转发/防火墙归运维方 |

- **Linux:** 设备缺失时由守护进程创建,客户端上尚未配置的认领地址也会被配上;
  已存在的设备原样使用。客户端需要 `net.ipv4.conf.<tun>.rp_filter` 与
  `net.ipv4.conf.all.rp_filter` 都为 `0`;服务端需要 `ip_forward = 1`。缺少
  前置条件时会拒绝并打印要执行的命令。
- **macOS:** 客户端所声明的 `/32` 或 `/128` 由守护进程配置。运维方安装 pf 的
  `route-to` 规则,把来自这些地址的回包送回 utun;服务端打开
  `net.inet.ip.forwarding` 并把每个认领路由到它的 utun。pf 规则是静态的时,
  请写固定的 `tun = "utunN"`;`auto` 会在日志里打印实际名称。已配置的地址在
  进程生命周期内保留:热重载移除的认领,其地址要到重启才消失。
- **Windows:** 服务端的 Wintun 适配器由守护进程创建。运维方为每个认领添加
  路由并打开转发/防火墙规则;客户端不支持(用 WSL2)。

完整配方见[部署文档](./deployment.zh.md#透明l3服务)。

### 一个完整示例

```toml
# server.toml - 服务端不为该服务绑定任何东西:它把 10.99.0.1/32 路由进自己的
# TUN 设备。最后一张表就是允许它这么做的开关:去掉它,下面的注册会被策略拒绝。
config_version = 2

[server]
allow_ports = ["8443"]

[server.control]
bind_addr = "0.0.0.0:2333"

# 控制通道始终使用 Noise —— 必需
[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # example key # security-scan:allow documentation example key

[server.clients.web]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # example key # security-scan:allow documentation example key

[server.transparent]
tun = "molehill0"
```

```toml
# client.toml - 客户端拥有 10.99.0.1:8443,并在自己的 TUN 设备上承载该地址,
# 应用就绑定在那里。一张表一种模式:这个进程只做认领,不做别的。
config_version = 2

[transparent]
tun = "molehill0"

[transparent.control]
default_addr = "203.0.113.5:2333"

# 控制通道的密钥对 —— 必需
[transparent.noise]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # example key # security-scan:allow documentation example key
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # example key # security-scan:allow documentation example key

# 转发客户端提供的同一个只读状态 API(可选)
# [transparent.status]
# bind_addr = "127.0.0.1:9090"
# token = "a-long-random-string" # security-scan:allow documentation placeholder

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
```

多个认领只有在端口不同时才能声明同一个地址;而没有端口可路由的包——ICMP,以及
首个分片之后的分片——只有在恰好一个认领声明该地址时才会投递,否则宁可丢弃也不
猜测。`MOLEHILL_L3_STATS=1` 每秒打印一次数据面的累计计数(见
[诊断开关](#诊断开关按需开启));两端各自如何判断一个包属于哪个服务,见
[内部原理](./internals.md#transparent-l3-services)。

## 日志

和许多 Rust 程序一样,`molehill` 用环境变量控制日志级别。可选 `info`、
`warn`、`error`、`debug`、`trace`。

```shell
RUST_LOG=error ./molehill config.toml
```

以上命令只输出 error 级别的日志。

未设置 `RUST_LOG` 时,默认日志级别为 `info`。
工具命令(`--genkey`、`--gen-token`、`--check <config>`、`--show-config <config>`)
只输出请求的结果,不打印启动横幅,因此标准输出可以直接重定向
或捕获。

日志行带彩色级别(红色 ERROR、黄色 WARN、绿色 INFO、青色 DEBUG、紫色
TRACE)和当前 span 上下文,例如 `handle{service=ssh}:`——繁忙服务端的每
一行日志都告诉你它来自哪个服务。颜色只在终端上启用;重定向输出保持纯文本
(同样遵循 `NO_COLOR`)。`debug`/`trace` 级别下每行末尾会附加来源模块。

在服务端,控制会话、服务注册与控制通道的 `INFO` 行携带 `client=<name>`——
匹配到的 `[server.clients.<name>]` 条目;注册与控制通道行还带
`service=<name>`。每个服务的 `Listening at` 行只带 `service=`。

### 各级别的含义

级别表达的是**谁需要行动**,而不是事件听起来多严重:

| 级别 | 含义 | 例子 |
|------|------|------|
| `ERROR` | 需要人介入,工具自己解决不了 | 服务端**按策略**拒绝的注册(由客户端记录;服务端对同一事件的那条是 `WARN`)、监听器无法 accept、退避重试放弃 |
| `WARN` | 软件已自行处理,但值得留下一行 | 热重载没能启动的服务;客户端以退避重试的临时注册拒绝(只有第一次拒绝;之后的尝试为 `DEBUG`);一次后台修复替换了隧道 |
| `INFO` | 生命周期:某个东西启动、停止或改变了状态 | 服务注册成功、控制通道建立、关闭 |
| `DEBUG` | 单条连接或单次会话自己的事 | 访客的本地服务拒绝连接、数据通道结束、首次之后的每次重试、新流被放到了哪条 lane |

这些规则让繁忙日志保持可读：

- **一次失败的请求就是一条被关闭的连接。** 如果 `local_addr` 拒绝连接，该行记为 `DEBUG`；
  访客看到什么见[本地服务未运行](#本地服务未运行)。
- **会重复出现的状况只报告一次。** 客户端先于服务端不断重试时,只产生一条
  `INFO`/`WARN`,之后直到恢复都是 `DEBUG`;一次健康
  的运行不会产生任何 `WARN` 或 `ERROR`。`tests/log_budget_test.rs` 用真实
  二进制测量这一点,所以这是被强制执行的保证,而不是意图。
- **`RUST_LOG=debug` 是排障级别**,内容多是预期之中的:每条连接的细节都在
  那里。

### 诊断开关(按需开启)

下面的开关分两类:一类是上报开关,打开后给出聚合诊断(每个对象每秒一行
`INFO`,默认关闭);另一类改变行为或安排一次诊断性的搬移,各自的出厂默认
写在行内(多数关闭,隧道死亡规则默认开启)。打开某个上报开关,才会输出
需要提高 `RUST_LOG` 才能看到的行：

| 开关 | 输出 | 内容 |
|---|---|---|
| `MOLEHILL_MUX_STATS=1` | 每个 tunnel 每秒一行 | yamux 组帧累计计数(`written`、`read`、`bytes`)——即每秒帧数,配上一次 CPU 采样就是每帧 CPU |
| `MOLEHILL_MHD_STATS=1` | 每进程每秒一行;抵达与通道窗口在有流量时每个转发服务每秒一行 | 载体的累计计数与分相计时:两个方向的 run、数据报与负载字节数(`rx_runs`/`rx_datagrams`/`rx_bytes` 与 `tx_*`),以及花在各相上的微秒数——`tx_build`(状态机填充一个 run)、`tx_send`(把 run 交给内核的那次系统调用)、`rx_total`(收到的一个数据报,从入口到返回)及其三段:`decode`、`ack`、`append`(把负载拷进流的接收缓冲)。`tx_build`/`tx_send` 每轮都计时;接收侧的三相**每十六个数据报采样一个**,因此读数要除以各自的 `_n`。**`lane_seal` 是车道密码自己的密封**——每个数据报一次——它和记录层的 `seal`、`open` 印在同一行,因此可以分别读取车道密码的每数据报成本与记录层的每记录成本。实测载体对比归[基准测试](benchmarks.zh.md#mhd-在哪里赢在哪里输2026-11-19)负责。那条每秒一次的**访客抵达**行就是拆分——改成每秒一次,是因为五秒长的格子在十秒窗口下什么都不打印:`paired_*` 是从接受到配到通道,`first_*` 是从配对到访客第一个字节,各自给出该窗口的 p50、p99 与最大值——这两个数才能说明一次慢抵达是「池里没有通道」还是「转发循环没应答」。它在客户端一侧的对应行是 **`client data channel, open to prologue`**,从另一端报告同一个窗口:`open_*` 是池的放置加上车道自身开流,`ready_*` 一直算到隧道前导写完——因为只看一端读到的配对等待,说不清是哪一端花掉的。六条「慢等待」行会在旁边打印,在该开关打开时为 `info`:四条取同一个**五毫秒**刻度,这样一次等待可以被当作整体来读,并拆到两端:一次慢 mhd **开流**(自带 `sel_us` 选择字节、`hs_us` 握手、`hello_us` 问候与确认的拆分)、一次慢**配对**(`wait_us` 到通道出现、`write_us` 在其上写命令、`paired_us` 为两者之和)、一次慢的**客户端开流**(`us` 配 `hs_us` 与 `ack_us`),以及一次慢的**客户端数据通道**(`started_us` 从 spawn 到首次轮询、`open_us` 池的放置加上那次开流、`ready_us` 直到前导写完)——另两条取**一毫秒**刻度,位于密封开流自己的路径上:`mhd opening write waited for room`(`wait_us`:选择字节在等连接自己的准入)与 `mhd tunnel open_stream took a millisecond or more`(`open_us`:包含它的那次车道开流,在 `DERIVED_REGISTERED_SELECTOR` 之前它带着一整个往返)。两行都带着请求所要求的 group id,但那只是意图的标签、不是身份:通道是从队列里被谁取到就归谁配对的,所以两端的窗口只能按分布比较,不能按事件配对。同一个刻度正是重点——一个比它要找的等待粗四倍的仪器,会报告一个健康系统。这些**只在该开关打开时**采集,因此默认运行不会为它们读时钟 |
| `MOLEHILL_STREAM_MIGRATION=0` | 无(它改变行为) | 关掉排空点搬移。一条已被证明是 bulk 的访客连接默认会被搬到另一条载体:在帧边界停下、精确排空、再重新配对,这样「类策略」才能安置一条在任何证据出现之前就已开通的连接。它在干净路径与两条**载体**丢包格上都赢;当丢包发生在**访客**一侧时它不赢(搬过去的连接卡在内核载体的速率上限上),这个开关就是为那种部署准备的。要在服务端**和**客户端同时设置:两端必须一致。 |
| `MOLEHILL_TUNNEL_STATS=1` | 每进程每秒一行 | 每条多路复用隧道承载的字节数,格式 `序号:已交付/已写入`,按 pool 的 tunnel 顺序编号(旁边的 pool-stats 行才有 tunnel 名)——车道计数在 L4 的对应物,用来判断不同 carrier 上的隧道速率是否有材料性差异。计数本身是每条隧道上每轮 IO 两次 relaxed 原子加;该开关只启动报告线程 |
| `MOLEHILL_MHD_SEAL=0` | 什么都不发(它改变行为) | 对单个进程**关掉车道根密封**。密封默认开启,`mhd` 车道的机密性就来自它:一条流的密钥由它所在车道的握手派生,所以后来的流不必自己再握手。这个暗门的存在只为把密封成本放进一个变量做 A/B,**不是部署开关**:一旦设上,每条 `mhd` 车道的负载都会明文过网,只有控制通道和任何 TCP 隧道仍是密封的。`MOLEHILL_MHD_SEAL=1`(或未设置)才是交付行为 |
| `MOLEHILL_POOL_STATS=1` | 每个存活 pool 每秒一行 | pool 的 key、carrier、size、配置的 count、UDP floor、存活 stream 数、pinned peer 数、每个 tunnel 的 `streams/pending/pinned/carrier/phase`、进行中的切换(`id/target:phase`)、carrier 规则所判定的每条隧道累计 mhd `datagrams_out/retransmits`(非 mhd 隧道为 `-`),以及每次尺寸变化的理由时间线(`+repair:1->2`、`+mix:7->8`、`-mix:8->7`、`-dead:2->1`、`-handover:2->1`;`+mix`/`-mix` 是优化收敛,`+repair`/`-dead` 是故障修复)——健康运行没有修复或死亡事件,而 `size` 低于 `count` 的 pool 就是修复正在被拒绝的 pool |
| `MOLEHILL_PLACEMENT_STATS=1` | 每进程每秒一行 | 该区间的放置情况:次数、回退到其它 tunnel 的次数、候选与选中负载之和、`mean_spread`(做放置那一刻「最优候选」与「最差候选」之间平均相差多少个流槽位,也就是更聪明的规则本可以赢到多少),以及 open 延迟的均值与最大值 |
| `MOLEHILL_UDP_STATS=1` | 每进程每秒一行 | UDP affinity 表的大小、淘汰次数,以及每个 worker 的 pinned peer 数 |
| `MOLEHILL_DATA_CARRIER=tcp\|mhd` | 不打印(它改变行为) | 强制数据面拨号使用的 carrier,供需要把两条路径分开的测试或测量使用:`mhd` 让 mhd 失败即终结而不再回退,`tcp` 直接跳过那次尝试。它不是部署选项——carrier 在运行时决定,因为哪一种能用是网络的性质——取值不是这两个时会报告并忽略。要**测量回退**而不是强制它,应该在路径上封掉 UDP:基准模型里的 `udp_blocked` 条件做的就是这件事,量的正是产品自己的决策 |
| `MOLEHILL_CARRIER_SWITCH_AT=<秒>` | 触发时每个认领一行 | 在该客户端的数据池启动这么多秒之后,把每条透明认领切到另一条 carrier,并请求对端排空它最忙的一条车道,于是补位的那条车道会用新 carrier 拨号。排空与自动策略用的是同一个双端约定:两端的该车道都不再接受新流、保留已在它上面的流(所以不会重排序),并且只有两端都确认其中已无流时才退役——因此仍承载长流的车道不会被夺走,切换的效果体现在随后的新流上。它的用途是**测量**一次 carrier 切换能换来什么、代价是什么——生产行为是客户端内部的、由实测驱动的决策,不是旋钮——取值不是整数秒时会报告并忽略 |
| `MOLEHILL_TUNNEL_SWITCH_AT=<秒>` | 触发时每个 pool 一行 | 上一个开关在 L4 的对应物:多路复用 pool 启动这么多秒之后,把该 pool 当前 carrier 的一条隧道移出新的放置,保留已在它上面的流(所以不会重排序),并只有当它既无 stream 也无 pinned UDP peer 时才退役——随后修复会按另一条 carrier 拨补位。一直不安静(承载长流)的隧道在排空预算到期后回到服务,补位无法建立时切换被放弃、交给普通修复——pool 永远不会一直缺一条隧道。它的用途是**测量**逐隧道切换的代价与其补位能接住什么,与 L3 的诊断开关对认领做的事一样;它不是部署旋钮,取值不是整数秒时会报告并忽略 |
| `MOLEHILL_TUNNEL_DEATH_RULE=0` | 每次载体变更一行 | **关闭** pool 的死亡规则,该规则**默认开启**:承载流量时死掉的隧道会被计数,30 秒内死两条——或者两分钟内死三条,对应那种"慢慢烂"而不是"一下子塌"的路径——就把端点的 carrier 决策移到 TCP——不探测、不 handover,因为它定罪的那些隧道已经没了。会弄死 mhd 隧道的路径,就是 mhd 干不了的路径;而丢包路径(mhd 该保留的那类)一条都不会死:在 `chatty` 时间线上实测,5% 丢包阶段和干净阶段都是 0 次,限速阶段 2-13 次。这个开关是给测量臂、以及给"原因无法被这条规则知道"的路径用的 |
| `MOLEHILL_TUNNEL_RATE_RULE=1` | 每次载体变更一行 | 开启 pool 的**速率规则**,**默认关闭**:它按"一个窗口内完成了多少条流"对比这个 pool 自己的近期最好值——低过五分之一、连续三个窗口——就把端点的决策移到 TCP。在 `chatty-shaped` 上实测:它确实检测到了限速,但仍然切得太晚(限速阶段 170.2、188.1 连接/秒,而死亡规则是 215.0),因为速率需要一个窗口,而死亡是即时证据。这是测量臂,不是策略 |
| `MOLEHILL_TUNNEL_CARRIER_RULE=1` | 每次探测事件或迁移每个 pool 一行 | 为本进程**开启**多路复用 pool 的载体规则(默认关闭,原因见下)。投递判定那一半现在始终以有界的投递守卫开启;本开关增加探测并取代该守卫。该规则每秒读取一次:对端交给每条 mhd 隧道多少字节,本端收到与重传了多少。**停止交付**的隧道(交付率 < 对端移交量的 60%),或**既在对抗又在丢东西**的隧道(重传 ≥ 4% **且**交付率 < 90%),连续三个窗口成立,就把端点的 carrier 决策移到 TCP 并把那条隧道 handover 过去:此后每次修复都拨 TCP——这是回退自己的机制,只是依据是测量到的证据,而不是某次拨号恰好失败。只是在重传(≥ 4%)而仍在交付的隧道,是一条需要**测量**的路径:规则通过 hatch 驱动的同一种无扰动 handover 把一条隧道交给另一载体,新流仍像平时一样在池的各隧道上放置(最初的写法把每条新流都优先路由给探测隧道,在短连接流量上比较的是放置而不是载体),然后按每秒携带字节比较两个载体——显著更多则切换端点的 carrier 决策(受同样的切换冷却约束),显著更少则归还隧道并退避十分钟,而窗口内没有携带任何流量的探测按"未测量"处理而不是下判。阈值与单侧形状(mhd → TCP;TCP 隧道的重传状态留在内核里)见 [internals.md](internals.md#the-tunnel-pool)。**为何默认关闭**:从未有测量表明它能改善任何一个格子。在 `chatty` 负载、1250 包/秒的限速下,回退在几秒内就把池子移到 TCP,判决还没确认;在 5% 丢包的腿上,短连接负载在规则拿到它所需的流量之前就已经在 mhd 上垮掉(HANDOFF.md,"the carrier-policy validation")。是否启用由操作者自行决定,并了解这一点。
| `MOLEHILL_L3_WIRE=ip` | 在该端选择纯 IP 线格式(若协商结果尚未如此) | 混合格式路径的诊断开关:强制 `StartForwardTransparent` 为 `Ip`,让一对 Linux 端点走一遍 macOS/Windows 对端会走的转换。取值 `ip`/`vnet`/`auto`;其他值在 debug 级别提示后忽略。不要把它当部署调参——服务端会根据两端设备协商格式 |
| `MOLEHILL_L3_STATS=1` | 每条透明数据路径每秒一行、每条退役车道一行,以及该设备上每条认领每个车道槽位一行 | 先给出数据面的累计计数——`forwarded`、`dropped(not_ip, malformed, unclaimed, no_slot, no_channel)`、`channel_errors`——再给出它的间隙与速率(`read_gap_max_ms`、`write_gap_max_ms`、`queue_wait_max_ms`、`offered_per_s`、`forwarded_per_s`):这三样合起来才能分清是帧不再到达、不再入队,还是不再被承载。**退役的车道**会有一条 `gone` 行,带上它承载过与丢掉的东西(`offered`、`enqueued`、`overflow`、`disconnected`、`injected`)。随后**每个认领槽位**一行:`live`、`lane`、`carrier`、`flows`、`forwarded`、`no_channel`、`offered`、`enqueued`、`overflow`、`disconnected`、`injected`,对端对该车道的自报(`peer_offered`、`peer_refused`),以及 `draining` / `peer_draining`。这是区分「车道集合」与「全部堆在一个车道上」的依据(流量全在 `member=0` 就说明该认领没有在分散);槽位上的 `no_channel` 就是该车道死亡期间被丢弃的流量;而 `peer_*` 那一对是本端看不到的另一半——损失发生在投递那一端时,判断载体靠的就是它 |

这些计数都是累计值:知道窗口的读者——或者取一轮运行的第一行与最后一行——
就能算出每秒速率与单位成本。pool 与 placement 两行就是共享 pool 的 S1
观测(它做什么,以及为什么这些数字是聚合而不是逐个事件:
[internals.md](internals.md#the-tunnel-pool))。`MOLEHILL_STRIPE_COUNT` 是内部
测量用的覆盖开关,只决定一个访客的组**起步**时有多宽;生产默认从一条开始,
没有对应的配置键。

## 调优

按负载选择 `tunnels` 与数据加密开关的方法
[决策树](#选择配置决策树)(含实测花费与验证方式)。本节讲逐连接层面的
旋钮。

自 v0.4.7 起,molehill 默认在每条 TCP 连接上启用 TCP_NODELAY:控制通道、
数据面隧道、每条数据通道两端、面向访客的 socket、以及客户端连接本地服务的
连接。这对延迟与交互式应用(SSH、RDP、Minecraft 服务器)有益。


这些 socket 上也默认启用 TCP keepalive(空闲 20 秒、探测间隔 8 秒),因此
被 NAT 或中间设备静默丢弃的池化数据通道会被检测到,而不会发给访客。

### mhd 载体的宿主 socket 缓冲

mhd 数据面为每个 UDP socket 申请 **32 MiB** 的接收与发送缓冲;载体自己的窗口是每条
连接 16 MiB。Linux 会把 socket 请求截到 `net.core.rmem_max` / `net.core.wmem_max`
——**原版主机上是 208 KiB**——却仍然报告成功,所以申请到的并不是真正拿到的。实际
拿到低于申请值的进程会以 `INFO` **只报告一次**,写明拿到的这一对数值与两个 sysctl。
在承载 mhd bulk 的主机上满足这个申请:

```bash
sysctl -w net.core.rmem_max=33554432
sysctl -w net.core.wmem_max=33554432
```

用 `sysctl.d` 让它持久化;进程在启动时重新读取实际拿到的尺寸。被截断的 socket
不会报错——窗口仍然限制在途数据——但突发会更快溢出缓冲,表现出来就是重传与崩塌的
bulk 速率,而不是一个错误。在引擎 1400 字节的数据报下(这是上限;会话会缩到路径
MTU),10 Gbit/s 约等于每秒 893 000 个数据报;逐包 AEAD 是载体的结构性成本
([内部原理](./internals.md#mhd-datagram-size-follows-the-path-mtu))。


## 状态 API

一个可选的只读接口，显示正在运行的**客户端**承载了什么：它的 profile、
服务、会话(含健康与失败状态)、各隧道池(含每隧道字节数与 mhd ARQ 健康)、
每个数据端点的 carrier 决策,以及透明客户端的 claim 与 lane。
单个 HTTP 端点上的 JSON。前端是另一个程序，沿用 mihomo external-controller
的那种分离：把面板或脚本指向这个端点即可，本守护进程不带 UI。

```toml
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # example key # security-scan:allow documentation example key

[client.servers.edge]
control_addr = "server.example.com:2333"
identity = "host"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # example key # security-scan:allow documentation example key
noise.data_enable = true # 可选。加密该 profile 的数据通道(隧道与 lane)。默认:true;控制通道恒为 Noise

[client.status]
bind_addr = "127.0.0.1:9090"   # 建议默认:回环地址
token = "一串足够长的随机字符串" # 必填;一段不含空白、至少 8 个字符的文本(`--check` 在少于 32 个字符时警告,`molehill --gen-token` 生成 64 个字符) # security-scan:allow 文档占位

[client.services.echo]
server = "edge"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:2334"
```

token 必须至少八个字符且不含空白;加载会拒绝更短或含空白的值,`--check` 在少于 32 个
字符时警告——生成的 token 是 64 个十六进制字符(256 位)。

**应答是分层的。** 顶层元数据标明契约与进程:`schema_version`(形状不兼容时递增;
增量字段不改变它)、`version`、`commit`、`protocol_version` 与 `uptime_s`。
`summary` 统计服务、claim、池与会话。`summary.services` 与 `summary.claims` 各自报告
`configured`、`active`、`down`(`configured` - `active`),并把其余的分成 `disabled`、
`registering`、`rejected` 与 `disconnected`,因此故意禁用的条目可以和故障区分开读。

**Profile。** `profiles[]` 列出客户端运行的每个 server profile——每个配置的
`[client.servers.<name>]` 条目(包括被禁用或没有启用服务的),或者透明客户端为每个
claim 生成的 profile——含 `name`、`enabled`、`identity`(它拨号用的
`[client.identities.<name>]`)、`control_addr`、解析后的 `data_addr`、`carrier`
(`auto`、`mhd` 或 `tcp`:配置的偏好,而不是某条存活隧道当前实际用的载体)、
`tunnels`(解析后的 pool 宽度;不支持 `multiplex` 的构建上为 `null`;L3 claim 的流量
用的是它的 lane 预算,不是这个字段)、`data_enable`,以及 `session_id`(承载该
profile 已启用服务的存活会话;没有则 `null`)。被禁用的 profile,或没有启用服务的
profile,`session_id` 为 `null`。

**会话。** `sessions[]` 列出每条控制会话(`id`、`endpoint`、`profiles`、
`connected`、`state`、`failures`、可选的 `last_error` 与 `retry_in_ms`、
`services`、`pools`),无论它是否回答本次请求;热重载新增的会话可见,同一端点上
的两个会话是两条记录。`profiles` 是使用这条会话的已启用服务所属的 profile 名称
(多个 profile 共享一条会话时会有多个)。`connected` 表示该会话是否在共享的
100 ms 预算内回答了本次快照。`state` 是会话自身重连循环最后知道的状态:
`connecting`(解析、拨号或握手)、`connected`、`backoff`(等待重试)或 `failed`
(致命的协议或心跳错误结束了任务,需要人处理)。`failures` 是当前故障中连续
失败的尝试次数;`last_error` 是故障期间最后一次失败的句子;`retry_in_ms` 只在
`backoff` 时出现。因此繁忙会话可能显示 `connected: false` 且
`state: "connected"`(它错过了 100 ms 探测);重连中的会话显示
`state: "backoff"` 并带原因;新会话显示 `state: "connecting"`。

**服务。** `services[].configured` 是解析后的形状:`kind`、`enabled`(生效开关:
服务自身或所属 server profile 被禁用时为 `false`,此时实际状态为 `disabled`)、
`profile_enabled`(profile 自己的开关;与 `enabled` 一起能看出是哪一层关闭)、
`profile`(它所用的 `[client.servers.<name>]` 名称)、`session`(它拨的服务端
端点)、`session_id`(承载该 profile 已启用服务的 `sessions[].id`,没有则
`null`)、`data_transport`(`noise` 或 `plain`)、`remote_addr` 与 `local_addr`
(透明 claim 省略 `local_addr`)。`services[].actual.state` 为 `active`、
`registering`、`rejected`、`disabled`,或没有会话应答时的 `disconnected`;被拒绝
的服务还带服务端给它的 `error` 句子;而 `disconnected` 是会话不可达时服务
呈现的状态,原因看其会话的 `state` 与 `last_error`。服务端因可以消除的条件
拒绝的服务——端口被占用,或地址仍被另一条注册占用——在重试退避期间保持
`rejected` 并带着那个 `error`,一旦某次重试成功就报告 `registering` 与 `active`;
策略性拒绝则保持 `rejected`,直到一次重连(服务端在更宽策略下重启)或配置重载
重新播放它。运行时的增删跟随热重载。`actual.local_failures` 统计该服务的会话放置它
以来连接本地后端失败的次数,`actual.last_local_error` 是最近一次失败的句子(没有失败时
不出现);死掉的后端让 `actual.state` 保持 `active`,因为没有健康检查(见
[本地服务未运行](#本地服务未运行))。

**池。** `pools[].configured.size` 是要求的宽度;`actual.size` 是存活数
(carrier 混比持有备用隧道时最多比配置宽度多两条);
`session_up` 为 false 表示所属会话没有应答(注册表里的旧计数器被抑制);
`actual.streams`、`pending`、`idle_tunnels`、`busiest_streams` 与
`accepting_tunnels` 是利用情况;`grows`、`shrinks`、`handover` 与每隧道计数器
都是实际值。`session_up` 为 false 时这些存活计数与 `tunnels` 为零或空,
`configured.size` 保留。快照锁被短暂占用时不再丢掉整个池——状态查询会等待快照。
池属于一条连接:一次重连(或客户端关闭)会关掉旧会话的池,因此 `pools` 每个端点
每种传输只显示一个,而不是每次重连一个。
`claims[].configured.lanes` 是预算份额;`actual.lanes_live` 与 `actual.lanes` 是
实际挂上的。**TCP** 载体上两个仅 mhd 有的计数为 `null`;隧道、它的 carrier 以及
已收/已发字节仍然会返回。

**载体。** `carriers[]` 列出每个已被应答会话做出 carrier 决策的数据端点,每个
端点每条会话一条;决策按端点划分,因为网络路径按端点划分,尚未拨过数据面的
profile 没有条目。`carrier` 是当前选定的 carrier(`mhd` 或 `tcp`);`preference`
是做出该选择时的配置偏好(`auto`、`mhd` 或 `tcp`);`reason` 是最近一次决策自己
的句子——初始选择、导致回退到 TCP 的 mhd 失败、一次有意切换的依据,或 mhd
恢复可用;`since_s` 是该决策距今多久。`reconsider_in_ms` 在有重新决策待发生时出现:回退后下一次 mhd 探测,或
一次切换保持期的结束。因此回退到 TCP 在这里可读,尽管它的 `INFO` 行只打印
一次;回退的冷却时间过去后,新通道会再次尝试 mhd,而 `carrier` 会一直显示
`tcp`,直到 mhd 真正建立。没有 carrier 选择的构建返回空数组。

```json
{
  "schema_version": 1,
  "version": "1.1.0",
  "commit": "v1.1.0",
  "protocol_version": "6.2",
  "uptime_s": 1234,
  "summary": {
    "services": { "configured": 2, "active": 1, "down": 1, "disabled": 0, "registering": 0, "rejected": 0, "disconnected": 0 },
    "claims": { "configured": 1, "active": 1, "down": 0, "disabled": 0, "registering": 0, "rejected": 0, "disconnected": 0, "lanes_configured": 2, "lanes_live": 1 },
    "pools": { "live": 1, "tunnels_configured": 4, "tunnels_live": 4, "streams": 2 },
    "sessions": { "configured": 1, "connected": 1 }
  },
  "profiles": [
    { "name": "edge", "enabled": true, "identity": "host", "control_addr": "server.example.com:2333", "data_addr": "server.example.com:2333", "carrier": "auto", "tunnels": 4, "data_enable": true, "session_id": 0 }
  ],
  "sessions": [
    { "id": 0, "endpoint": "server.example.com:2333", "profiles": ["edge"], "connected": true, "state": "connected", "failures": 0, "services": 1, "pools": 1 }
  ],
  "services": [
    {
      "name": "db",
      "configured": { "kind": "tcp", "enabled": true, "profile_enabled": true, "profile": "edge", "session": "server.example.com:2333", "session_id": 0, "data_transport": "noise", "remote_addr": "127.0.0.1:8080", "local_addr": "127.0.0.1:8081" },
      "actual": { "state": "disconnected", "local_failures": 0 }
    },
    {
      "name": "web",
      "configured": { "kind": "transparent", "enabled": true, "profile_enabled": true, "profile": "edge", "session": "server.example.com:2333", "session_id": 0, "data_transport": "noise", "remote_addr": "10.99.0.1:8443" },
      "actual": { "state": "active", "local_failures": 0 }
    }
  ],
  "pools": [
    {
      "key": "session:server.example.com:2333:noise",
      "configured": { "size": 4 },
      "actual": {
        "session_up": true,
        "size": 4,
        "streams": 2,
        "pending": 0,
        "idle_tunnels": 3,
        "busiest_streams": 2,
        "accepting_tunnels": 4,
        "grows": 0,
        "shrinks": 0,
        "handover": null,
        "tunnels": [
          { "index": 0, "streams": 2, "pending": 0, "accepting": true, "carrier": "mhd", "delivered_bytes": 0, "written_bytes": 0, "mhd_datagrams_out": 9, "mhd_retransmits": 0 }
        ]
      }
    }
  ],
  "carriers": [
    { "session_id": 0, "endpoint": "server.example.com:2333", "carrier": "mhd", "preference": "auto", "reason": "auto: mhd first", "since_s": 1234 }
  ],
  "claims": [
    {
      "name": "web",
      "endpoint": "10.99.0.1:8443",
      "configured": { "lanes": 2 },
      "actual": {
        "state": "active",
        "lanes_live": 1,
        "flows": 2,
        "lanes": [ { "slot": 0, "flows": 2, "handover": false } ]
      }
    }
  ]
}
```

示例同时放了转发服务(`db`)与 L3 claim(`web`)以展示两种形状;真实应答只会是其中一种
模式。`tunnels` 数组截断显示,计数覆盖整个池。

透明(L3)客户端把同一个块写成 `[transparent.status]`;应答会连同它的池一起带上认领与其 lane。

没有这个块时功能关闭：不监听端口，也没有可查询的端点。写了它：

- `GET /status` 就是报告:请求携带 `Authorization: Bearer <token>` 时返回
  `application/json`,否则返回 `401` 与 `WWW-Authenticate: Bearer` 质询。比对走摘要,
  时序不泄漏 token 的任何信息。`HEAD /status` 返回同样的响应头但没有响应体。
  `OPTIONS /status` 应答浏览器的预检(`204`,无响应体)且不要求 token,并列出
  `GET, HEAD, OPTIONS` 为允许的方法、`Authorization` 为允许的请求头。其他方法返回
  `405` 并带 `Allow: GET, HEAD, OPTIONS`;其他路径返回 `404`。
- 应答把每个配置的服务/claim 与其实际状态并列,并把每个活跃池的配置宽度与
  实际隧道、流分布、每隧道计数器并列;每个数据端点的 carrier 决策给出其
  carrier、原因与时间。`disconnected` 表示配置了但没有会话
  应答;处于重连间隙的会话是应答里的一段空白,而不是错误:还知道的就照实显示。
- 每个响应都带 `Access-Control-Allow-Origin: *`,`401` 与 `405` 也不例外,因此另一
  origin 上的浏览器面板可以发送它的 bearer token,并同时读取报告与拒绝;响应还带
  `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。
- 监听器在启动时绑定:当 `bind_addr` 无法绑定时,客户端启动失败并报出点名
  `status.bind_addr`(或 `transparent.status.bind_addr`)的错误,而不是在没有所配置
  端点的情况下继续运行。
- 为什么在客户端而不是服务端:隧道池与 lane 分配器是客户端的,而服务端
  自身的每隧道健康也以隧道报告的形式到达客户端——一个进程已经握有
  全部图景。控制端口承载的是客户端的协议与其认证,不是 HTTP;教它嗅探
  请求等于把一个解析器放到数据面唯一信任的连接上,所以这是一个
  独立的监听器。

**从 0.11.1 升级:** 扁平字段已移到 `configured` / `actual` 下:
`services[].{kind,remote_addr,local_addr}` -> `services[].configured.*`,
`services[].state` -> `services[].actual.state`(透明 claim 的 `local_addr` 省略,
车道看 `claims[].configured.lanes`), `pools[].count` ->
`pools[].configured.size`, `pools[].size` -> `pools[].actual.size`,
`pools[].{grows,shrinks,handover,tunnels}` -> `pools[].actual.*`,
`claims[].lanes` -> `claims[].actual.lanes`。`pools[].carrier` 已移除,载体看
`pools[].actual.tunnels[].carrier`。`summary` 是新增的。请更新读取旧形状的
面板或脚本。

把它绑定到回环之外,等于发布这台机器自身的拓扑——请带着 token、放在
主机已有的防护之后,刻意地做这个决定。

用裸 `curl` 发送一个头、一个路径即可读取 JSON。

```sh
# 每隧道健康:各隧道承载了多少,载体让它重发了多少
curl -sS -H 'Authorization: Bearer <token>' http://127.0.0.1:9090/status \
  | jq '.pools[].actual.tunnels[] | {index, carrier, delivered_bytes, mhd_retransmits}'

# 轮询观察重发计数:载体在丢流量时重发数以千计,健康时几乎为零
# (这正是载体规则所依据的信号)
watch -n 1 "curl -sS -H 'Authorization: Bearer <token>' http://127.0.0.1:9090/status \
  | jq '.pools[].actual.tunnels[].mhd_retransmits'"
```

## 示例与部署

常见场景的完整示例(最小配置、Noise、UDP、合并一个文件、iperf3)、
systemd 单元以及容器 / compose / Quadlet 部署见[部署与示例](./deployment.zh.md)。

## 使用说明

### 心跳

- 客户端根据服务端在会话确认里声明的节奏推导超时:`max(10 秒, 2 ×
  server.control.heartbeat_interval + 5 秒)`。除非需要别的取值,服务端 profile 的
  `heartbeat_timeout` 保持不设置;低于推导下限的取值会在会话连接时被拒绝,消息中同时给出服务端的
  间隔与所需下限——该会话以一条 `ERROR` 结束且不再重试,进程与它的其他会话
  继续运行。下限取决于服务端当时声明的节奏,因此适合空闲服务端的取值(节奏
  30 秒,下限 65 秒)会被繁忙的服务端拒绝(节奏 60 秒,下限 125 秒)。
- 一条会话只有一个计时器,因此超时是会话级的事实,归服务端 profile 所有:服务
  无法覆盖它,因为想要更快检测的服务仍会与同胞服务共用这个计时器;要给某个服务
  不同的计时器,就给它另一个 profile。`heartbeat_timeout` 设为 0 则禁用检测。
- 设置 `server.control.heartbeat_interval = 0` 可禁用心跳,此时客户端没有可
  推导超时的节奏。

### 本地服务未运行

- **服务在其客户端运行期间始终处于注册状态。** 没有健康检查,也没有由健康
  状态驱动的注销:`local_addr` 不必在客户端启动时就绪,它宕机时也不会从
  服务端撤下任何东西。
- 请求无法转发到 `local_addr`(连接被拒、超时……)的访客,**只有该连接**
  得到一次失败的请求——这与任何反向代理面对死掉的后端时一样。访客侧看到的
  是连接被关闭或重置;原因记录在客户端日志里(`service=<name>`)。其他访客
  以及该客户端的其他服务都不受影响。
- 恢复后端不需要对 molehill 做任何操作。随时启动即可,已经
  注册的服务会重新开始转发;后端反复重启也不会让客户端付出重新注册的代价。

### UDP 服务

- 数据报大小上限遵循服务的 `udp_buffer_size`(默认 2048 字节,最大
  65535):更大的数据报会在入口处被**截断**到这个大小——前
  `udp_buffer_size` 字节照常投递、其余部分丢弃——通道仍可用,但载荷短了。
  `udp_buffer_size = 1024`
  的服务实测:2000 字节的数据报到达后端时是 1024 字节,其回包到达访客时也是
  1024 字节。按服务实际发送的最大数据报来设置,两端写同一个值,并注意服务端
  在注册时会执行自己收到的那份副本的限制。
- **会话亲和**:来自一个访客地址的所有数据报走同一条数据通道,并在访客的
  整个会话期间通过客户端上一个专用本地 socket 离开——有状态 UDP 服务
  (Minecraft Bedrock/RakNet、QUIC、WireGuard 等游戏服务器)会看到稳定的
  `(ip, port)`,会话保持完整。
- 映射(及其本地 socket)在该对端安静达到其自适应寿命后清理:寿命是该对端观测到的
  最大间隔的四倍,并限制在 30–300 秒。下一个数据报会重新绑定新 socket,这改变了
  本地服务看到的源端口。

### 传输层

传输层配置——KK 密钥对与 `data_enable`——在[传输层文档](./transport.zh.md)
中逐步说明:每台主机生成一对密钥,把自己的私钥与对方的公钥写在一起。

- **数据加密**是唯一的传输层开关:服务端 profile 上的 `noise.data_enable`
  (转发客户端默认 true,透明客户端默认 false)。
  控制通道永远是 KK,没有开关。
- **没有代理。** 拨号器不再有代理实现;仍写代理键的配置会在启动时被拒绝。

### 热重载

- 运行中编辑客户端配置:一般性修改(Noise 密钥、地址,以及 `tunnels`、`carrier`、
  `noise.data_enable` 这类 profile 级数据面设置)会重启
  实例;添加、删除或修改服务则无需重启即可生效(服务在现有控制通道上
  注销/重新注册)。只改一个 server profile 的 `enabled` 开关会作为这些服务的
  停止/启动来应用，不重启实例;profile 的其他编辑都会重启它。透明(L3)客户端整个
  配置就是一个实例:对 `[transparent]` 的任何修改都会重启它。
- 运行中编辑服务端配置:对 `[server]` 的任何修改都会重启实例。服务端没有
  按服务的配置,没有可以增量应用的东西;它的客户端会自行重连并重新注册。
- 编辑期间保持文件有效——无效配置会在启动或重载时被拒绝,并继续运行
  之前的状态。

### 多服务与多实例

- 一个客户端配置可以转发多个服务(多个 `[client.services.<name>]` 块),
  多个客户端也可以连接同一个服务端。服务名是同一个客户端配置里的表键,
  因此在该客户端内唯一;服务端按会话与 id 标识服务而不是按名字,所以两个
  不同的客户端可以注册同一个名字——它只用来标注服务端的日志行。
- 在一台主机上运行多个独立的 molehill 对时,让各实例的监听 `bind_addr`
  使用不同的端口,并使用独立的配置文件([systemd 单元](./deployment.zh.md#systemd)展示了模板化实例)。

## 故障排查

| 现象 | 原因 / 修复 |
|---|---|
| `Server rejected service <name>: Port N rejected ... allow_ports` | 请求的 `remote_bind_addr` 端口未在服务端白名单中,或服务端禁用了动态注册。这是策略性拒绝:服务保持 `rejected`,直到一次重连(服务端在更宽策略下重启)或配置重载重新播放它。修复 `allow_ports` 并重启服务端,或重载客户端。 |
| `Port N is already in use` | 服务端上另一个服务(或程序)占用了该端口。客户端把该拒绝视为临时性的,并以退避重试(1 秒,翻倍到 30 秒),所以端口一旦释放,服务会自行变为 active——不需要重启客户端或重载配置。如果它一直不释放,换一个 `remote_bind_addr` 端口。 |
| `Protocol version mismatched ... Please update` | 一端运行的是不说本构建方言 **v6.2** 的 molehill(v1.1.0 服务 v6.1,v1.0.0 服务 v6.0,更早的版本各有自己的方言)。另一种方言的对端会在事故发生的连接上被拒绝,两个方向都一样;请两端一起升级。 |
| 客户端在服务端的 hello 始终不到达后停止并报出自己的协议版本 | 服务端早于本构建:它读到版本号、自己的版本检查失败并关闭该连接。请先升级服务端,或运行与服务端版本相同的客户端。 |
| 客户端记下 `Failed to do noise handshake`;服务端以 `WARN` 记录一次 `Refused a Noise handshake: the client key is not in any [server.clients] entry`(之后的失败为 `DEBUG`) | 客户端的 Noise 身份不是该服务端上的某个 `[server.clients.<name>].public_key`,或它的私钥不是其中之一的另一半。在 `[server.clients.<name>]` 条目中授权客户端公钥;Noise 密钥就是客户端的全部身份——没有 token 需要匹配。 |
| 服务端日志出现 `Refused an ingress connection: 256 handshakes are pending (or one peer holds 64)` | 服务端正处于未认证 TCP 握手待定的上限:某个对端一直没完成握手,或发生了洪泛。连接会在 accept 时关闭。这是拒绝服务防护边界,不是容量上限——见[服务端入站限制](#服务端入站限制)。 |
| `Failed to connect to <addr>: Connection refused` | 服务端未运行、`[client.servers.<name>].control_addr` 端口错误,或 `server.control.bind_addr` 不可达。 |
| 配置能启动,但连接时报地址解析错误(`failed to lookup address information`) | 这些地址键只检查字符串里有没有 `:`,并不按 socket 地址解析:`[client.servers.<name>].control_addr`、`.data_addr`、`server.data.bind_addr`。因此裸 IPv6 字面量(如 `"::1"`)能通过启动校验,却没有端口,解析地址时才会失败。始终写 `主机:端口`,IPv6 字面量要加方括号——`"[::1]:2333"`。(服务的 `remote_bind_addr` 反而会按 `SocketAddr` 解析,启动时就会拒绝。) |
| 反复出现 `Heartbeat timed out` | 网络路径丢弃了连接,或服务端卡住。配置值*低于*推导下限不会出现在这里——它在会话连接时就被拒绝。 |
| Noise 握手失败 | 密钥对不匹配:每端都需要自己的私钥和对方的公钥。 |
| UDP 流量不通 | 检查 `protocol = "udp"`;大于 `udp_buffer_size` 的数据报会被截断到该大小;空闲映射在其自适应寿命后超时。 |
| 有状态 UDP 会话(游戏、QUIC、WireGuard)中途断开 | 确保两端运行带 UDP 会话亲和的版本(≥ 本修复);静默超过自适应寿命的对端会在下一个数据报时重新绑定到新本地 socket(源端口变化)——保持通信或接受重新绑定。 |
| `Failed to read cmd: early eof` 警告 | 对端关闭了通道(重启或关停);客户端会自动重连。 |
| IPv6 认领的访客拿不到响应 | Linux 上先确认 `/128` 已在设备上(缺失时守护进程会配),再配置 `ip -6 rule from <addr>` 与表 100 的 `ip -6 route`,并在服务端打开 `net.ipv6.conf.all.forwarding=1`;本地地址缺失时拒绝信息会给出确切命令。macOS 需要 `inet6` 的 pf 规则;Windows 需要 `/128` 路由与 IPv6 转发。 |
| Linux 客户端报 `Interface <tun> does not exist. Prepare it first`(服务端则表现为注册被拒) | Linux 上守护进程会创建缺失的设备,所以这条信息说明创建失败(检查 `ip` 是否在 `PATH` 上、进程是否有 `CAP_NET_ADMIN`)或设备随后消失了。执行信息里打印的 `ip tuntap add dev <tun> mode tun` 与 `ip link set <tun> up mtu 1400`(配方见[部署文档](./deployment.zh.md#透明l3服务));macOS/Windows 会自己创建设备。 |
| 注册被拒:`This server does not serve transparent (L3) services: [server.transparent] is not configured` | 服务端自己的开关没打开,所以注册在看设备之前就被策略拒绝了。如果这台主机确实要路由所声明的地址,就**在服务端的**配置里加上这张表;否则从客户端去掉该服务。 |
| `Transparent service claims <ip>, but no local interface carries it` | 客户端必须拥有它声明的地址:执行信息里打印 `ip addr add <ip>/32`(IPv6 为 `ip -6 addr add <ip>/128`)以及对应的 `ip rule`/`ip route`(IPv6 加 `-6`)。 |
| `Reverse-path filtering is on (net.ipv4.conf.<tun>.rp_filter = 1)` | 注入的包携带访客的源地址,严格的检查会丢掉它们。执行信息里打印的 `sysctl -w` 行;`net.ipv4.conf.<tun>.rp_filter` 与 `net.ipv4.conf.all.rp_filter` 都必须读到 `0`。 |
| `Address <ip:port> is already claimed by another transparent service on this server` | 两个客户端声明了同一个端点;先到的声明在其注册存续期间一直持有。给其中一个换地址或端口。 |
| 在 `[client.services.<name>]` 里写 `protocol = "transparent"` 会被拒绝,信息指向 `[transparent.claims.<name>]` | 自己拥有公网地址的客户端不是转发客户端:把该条目搬到 `[transparent]` 表,并用 `--transparent` 启动那个进程。见[透明(L3)服务](#透明l3服务)。 |
| v1.0 配置被拒:`` `config_version = 2` is required; the version-1 configuration schema was removed in v1.1.0 `` | 加上 `config_version = 2` 并按当前 schema 改写,见[从 v1.0 迁移到 v1.1](#从-v10-迁移到-v11)。 |
| 因未知字段被拒(`default_token`、`[client.control]`、`[client.data]`、`public_bind_addr`、服务的 `remote_addr` / `token` / `noise`) | 这些键属于 v1.0 schema,已移除。客户端声明 `[client.identities.<name>]` 与 `[client.servers.<name>]`,每个服务用 `server = "<name>"` 指明 profile;服务端声明 `[server.clients.<name>]`。见[从 v1.0 迁移到 v1.1](#从-v10-迁移到-v11)。 |
| 因未知字段 `token`、`previous_token` 或 `default_token` 被拒(服务端 profile、`[server.clients.<name>]` 条目、`[transparent]` 或认领上) | 控制面没有共享 token:Noise 密钥对就是客户端的全部身份,`[server.clients.<name>]` 授权的是公钥与端口范围。删掉该字段;token 只留给状态 API(`[client.status].token`、`[transparent.status].token`)。见[从 v1.0 迁移到 v1.1](#从-v10-迁移到-v11)。 |
| `[transparent]` 表在启动时被拒并给出平台原因,或指明缺少 `transparent` 特性 | 透明客户端需要 Linux 或 macOS 并启用 `transparent` 特性(默认特性集的一部分)。Windows 可以提供透明服务端,但不能做客户端;请在 WSL2(Linux)或 Linux/macOS 上跑客户端。 |
| 透明服务的访客拿不到任何响应,`MOLEHILL_L3_STATS=1` 计入 `unclaimed` 丢弃 | 路由不完整:服务端需要一条把所声明地址送进自己设备的路由,客户端需要 `from <ip>` 规则及其表内路由(见[部署文档](./deployment.zh.md#透明l3服务))。`unclaimed` 是目标地址尚未被任何认领注册的包(重连窗口),`no_slot` 是认领已注册、但它所有成员都拒绝了新流——一次尚未结束的退役;`no_channel` 表示某个成员的队列已满,或该流所落的成员已经消失——具体是哪一个,看按槽位的那几行,其 `draining` / `peer_draining` 标志说明这是谁的退役。 |
