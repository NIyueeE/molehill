<p align="center">
  <img src="assets/molehill.svg" width="257" height="257">
</p>

<h1 align="center">molehill</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/NIyueeE/molehill.svg"></a>
  <img src="https://img.shields.io/github/v/release/NIyueeE/molehill.svg">
  <img src="https://img.shields.io/badge/rust-stable-93450a.svg">
  <img src="https://github.com/NIyueeE/molehill/actions/workflows/ci.yml/badge.svg">
</p>
<p align="center">
  <img src="https://img.shields.io/github/stars/NIyueeE/molehill.svg">
  <img src="https://img.shields.io/github/forks/NIyueeE/molehill.svg">
  <img src="https://img.shields.io/github/last-commit/NIyueeE/molehill.svg">
</p>

<p align="center">面向 NAT 穿透的安全、稳定、高性能反向代理，并支持透明（L3）客户端。</p>

[English](README.md) | [简体中文](README.zh.md)

molehill 通过一台有公网 IP 的服务器，把 NAT 后设备上的服务暴露到互联网，作用类似 [frp](https://github.com/fatedier/frp) 和 [ngrok](https://github.com/inconshreveable/ngrok)。

客户端选择暴露服务的方式：

- **转发（L4）** 服务端绑定公网端口，把连接中继进隧道。这是最常见的形态，也是这个领域所有工具的做法。
- **透明（L3）** 客户端**自己拥有那个公网 `ip:port`**。服务端把整个 IP 包路由进隧道，由客户端自己的内核应答访客，因此后端看到的是访客的真实源地址，服务端完全不持有该连接的连接状态。需要真实源地址时——例如邮件服务器、游戏服务器，或任何按对端记录日志、限流的服务——使用这种模式。Linux 与 macOS 两端都支持；Windows 可做服务端，Windows 客户端请跑在 WSL2 里。

<!-- TOC -->

- [molehill](#molehill)
  - [特性](#特性)
  - [基准测试](#基准测试)
    - [v1.0.0 一次运行](#v100-一次运行)
  - [快速开始](#快速开始)
  - [配置](#配置)
  - [部署](#部署)
  - [文档](#文档)
  - [开发](#开发)

<!-- /TOC -->

## 特性

- **透明（L3）客户端：NAT 后的设备拥有自己的公网 IP。** Linux 与 macOS 两端都支持；Windows 可做服务端，Windows 客户端请跑在 WSL2 里。`[transparent]` 表是一种独立的运行模式：服务端不绑定任何端口，把整个 IP 包路由进隧道，由客户端自己的内核应答访客——因此后端看到的是访客的真实源地址，TCP 保持端到端语义，服务端完全不持有该连接的 socket 与按流状态。全程不做地址转换,IPv4 与 IPv6 都承载。它下沉到转发路径所用的同一套引擎,因此协议与数据面是共用的。守护进程自己不安装路由：Linux 上它连接你创建的 TUN 设备；macOS 与 Windows 上它创建临时设备，因为这两个平台没有等价的持久设备，而路由、转发与防火墙规则仍归运维方。是否提供 L3 是**服务端运维方**的决定（`[server.transparent]`），没有它，认领会在查看任何设备之前被策略拒绝。各平台配方与所需权限见[配置文档](./docs/configuration.zh.md#透明l3服务)与[部署文档](./docs/deployment.zh.md#透明l3服务)。
- **高吞吐** —— 与 frp、rathole、nps 在同一主机、同一方法下实测;已发布的数字见[下文](#基准测试)。
- **小二进制** —— `minimal` profile 构建的客户端二进制为 **1.84 MiB**、嵌入式特性集为 **2.55 MiB**(2026-10-17 实测,见[构建指南](docs/build-guide.md))。
- **客户端声明服务** —— 服务端不需要逐服务配置:客户端声明要暴露的内容(包括公网端口),服务端通过 `allow_ports` 白名单与按客户端身份区分的 token 执行策略。
- **多服务端、profile 与身份** —— `[client.identities.<name>]` 与 `[client.servers.<name>]` 是同级表:服务命名一个服务端 profile,profile 拥有自己的控制/数据端点、token、池宽度、重连/心跳策略、carrier 偏好与数据加密。服务端授权命名的 `[server.clients.<name>]` 条目,每个都有自己的 Noise 公钥、token 与可选的端口白名单。每份配置都带 `config_version = 2`;`molehill --check` 显示生效映射。
- **多路复用** —— 转发服务的每个数据通道都作为 yamux 流跑在一个固定隧道池（服务端 profile 的 `tunnels`,默认 4）的某条隧道上——省去每条连接的握手、减少文件描述符，吞吐超越单条 TCP 流并隔离队头阻塞（丢段只停滞自己的隧道）。池在服务启动时建立、永不按负载调整大小（死亡的隧道会被修复）；数据面本身跑在 mhd 上（feature `mhd`），——mhd 会话建立不起来时回退到 TCP，想分开测两条路径时用 `MOLEHILL_DATA_CARRIER` 强制其一。透明（L3）认领是唯一不做多路复用的形态——它的通道**就是**它的载体连接,由车道预算分配,并随各认领流量的起落互相出借(`[transparent.data].lend`);profile 选项见[配置文档](./docs/configuration.zh.md)。
- **安全性** —— 每个被授权客户端都必须有 token，`allow_ports` 白名单限制客户端可暴露的端口。控制通道始终使用固定 KK 握手的 Noise:两端都知道对方的 X25519 静态公钥,中间人无法冒充任何一端,明文控制段会被拒绝，因为它会把每条数据通道鉴权所用的凭证暴露给路径上的任何人。两端没有密钥对就拒绝启动(`molehill --genkey`)。每台主机一对密钥,没有 PKI,也没有 CA。某个 *profile* 的数据通道或一条 L3 lane 在载荷自带加密时仍可走明文(`data_enable = false`)。
- **可选的状态 API** —— 一个带 token 的 `GET /status`，跑在自己的监听地址上，以 JSON 回答"这个客户端正在承载什么"，供面板或脚本读取。见[配置文档](./docs/configuration.zh.md)。
- **热重载** —— 支持配置文件热重载，动态添加或移除端口转发服务。

## 基准测试

单机对比（`访客 → 服务端 → 客户端 → 后端`，四跳都在同一台机器上），所有测量都穿过隧道：
探针拨的是每个工具的暴露端口，绝不直接连它转发的后端。
方法、读图与复现:[基准测试方法](docs/benchmarks.zh.md);设置背后的决策树,
以及值得在你自己路径上测的两个数:
[配置文档](docs/configuration.zh.md#选择配置决策树)。

### v1.0.0 一次运行

单机,`访客 → 服务端 → 客户端 → 后端` 四跳都在同一台机器上,所有测量都穿过隧道:
探针拨的是每个工具的暴露端口,绝不直接连它转发的后端。**2026-12-14** 的一轮 sweep,
使用 v1.0.0 二进制的默认值(`mhd` 载体在 4 条 UDP lane 上转发,每条 lane 自己承载自己的流;
控制通道与每条记录都用 AES-256-GCM 密封;服务**新开**的流按它承载的流量放到合适的载体上),
并列 frp 0.72.1、rathole 0.5.0 与 nps 0.26.10。一轮、没有 A/A 孪生臂,所以每一行都是逐格
读数,不是臂之间的速度差;可比性规则见[基准测试](docs/benchmarks.zh.md#可比性)。

记录是 `benches/records/results-bench-v1.0.0.json`:修订 `v0.11.2-11-g93bb859`,工作树干净,
指纹 `9e0c642f6b29cf1e`,172 个已测三元组。`just bench gate` 报 **PASS**,未使用基线;
这份记录成为下一份基线。

![molehill 与对端在阶段日程上的形态](assets/bench-v1.0.0-timeline.png)

同一轮运行的小倍数视图——每个阶段一个面板,每个工具一根棒棒糖线:

![逐阶段、逐工具的交互流 RTT](assets/bench-v1.0.0-stages.png)

**访客腿上逐阶段的交互流 RTT p99**（毫秒）。劣化阶段都是被整形的,所以那些列不标胜负;
`clean` 与 `clean#2` 不整形。样本数与完整读数规则见
[基准测试](./docs/benchmarks.zh.md#怎么读一个格子)。

| 工具 | clean | rtt100 | loss1 | loss1_deep | loss5 | rate20 | rate100 | rate100_shallow | loss1_rate100 | jitter | clean(重复) |
|---|---|---|---|---|---|---|---|---|---|---|---|
| molehill (L4) | 1.934 | 401.868 | 1053.948 | 1073.876 | 1654.997 | 426.805 | 197.491 | 3394.796 | 1187.981 | 108.630 | 2.344 |
| molehill (L3) | 1.471 | 401.625 | 1067.928 | 1069.747 | 1452.347 | 431.683 | 216.660 | 3941.060 | 1187.176 | 107.265 | 3.619 |
| frp | 1.641 | 401.593 | 1081.027 | 1057.870 | 2057.953 | 431.862 | 197.748 | 2904.542 | 1210.611 | 106.422 | 17.247 |
| rathole | 2.228 | 401.855 | 1059.825 | 1073.694 | 2441.820 | 436.156 | 197.902 | 3398.791 | 1212.432 | 106.033 | 2.633 |
| nps | 200.776 | 414.278 | 1069.295 | 1067.902 | 2122.145 | 429.066 | 197.086 | 3424.376 | 1220.308 | 115.860 | 101.394 |

**与 v0.11.2 相比。** 上一个 tag 公布的是同一批访客腿格子(不整形与整形的都在),用的是它
当时的模型、更短的日程,也没有无工具臂。两个都是 tag 位置,所以可以并排读。差值是这条发布线的走向;
门禁从不跨模型比较。两边都测的格子上,`molehill` (L4) 在 `clean` 读 **12.645 Gbit/s**
(原 8.641)、`clean#2` **14.929**(原 7.066)、`loss1` **12.547**(原 6.950);`jitter` 从
0.019 升到 **13.714 Gbit/s**,`clean` 的 p99 从 30.797 ms 降到 **1.934**;容量爬坡仍是
8/8 路流,上限从 8.696 升到 14.936 Gbit/s。`rtt100`、`rate20`、`rate100` 两边读一样,因为
这几格被 harness 自己的整形器限住,代理在里面没有可展示的份额。

**与 peers 相比。** 参照工具都是 L4 转发器,所以比的是 `molehill` (L4);`l3` 是本项目的
第二种架构,没有同形态(TUN 路径)的对端,所以它只出现在表里,不参与这项对比。不整形的
访客腿上,`molehill` 的 p99 是 1.934 ms,frp 1.641、rathole 2.228、nps 200.776;bulk 承载
12.645 Gbit/s,对 6.102、27.366、0.134。隧道腿(每个工具自己的 carrier 就在这一跳)上,
`loss1@tunnel` 对 `molehill` 是 65.718 ms,frp 104.605、rathole 258.502、nps 289.673;
`udp_blocked@tunnel` 是 1.711 ms,对 10.373、3.145、15.679。每承载 1 Gbit,`molehill` 花
0.518 CPU 秒,frp 0.555、rathole 0.289、nps 4.161。

容量爬坡:control、`molehill`(两种架构)与 rathole 维持 **8/8** 路流,frp **7/8**,
nps **5/8**。half-close 格:control、`molehill`(两种架构)与 rathole 返回 **65 536 字节**,
frp 与 nps 返回 **0 字节**。nps 在 `loss5@tunnel` 与 `rate100_shallow@tunnel` 上什么都没
承载(第一次尝试与重试都断在它自己的隧道上);记录把这两格留作 `-` 并写下仪器给出的原因,
`just bench gate` 把它们报为 peer finding,不算违规。

以上是本主机上的 v1.0.0 读数:只有同模型、同方法、同主机的运行才可直接比较。阶段日程、
这一轮自己的噪声下限、漂移与成本图,以及如何复现,见[基准测试](./docs/benchmarks.zh.md)。

想要数据面明文的部署,在服务端 profile 或该服务所属的 profile 上设 `data_enable = false`,同时保留
加密的控制通道;这个选择的代价见
[基准测试](./docs/benchmarks.zh.md#每个配置选择的代价逐项实测)。

这一轮其余的图包括：`bench-v1.0.0-capacity.png`（负载爬坡）、
`bench-v1.0.0-cells.png`(时间线格子)、`bench-v1.0.0-drift.png`(整轮运行中的 RSS、fd 与线程)和
`bench-v1.0.0-cost.png`(每承载 1 Gbit 的 CPU 秒数)。

## 快速开始

从 [release](https://github.com/NIyueeE/molehill/releases) 页面下载二进制,或者[从源码编译](docs/build-guide.md)以获得其他平台或更小的二进制。

与 frp 一样,服务定义都在客户端;服务端只设置策略(每个被授权客户端的 token 与公钥,以及 `allow_ports` 白名单)。

你需要一台有公网 IP 的服务器,以及一台 NAT 后、运行着要暴露的服务的设备。

假设你在家里的 NAT 后面有一个 NAS，并且想把它的 ssh 服务暴露在公网上：

1. 在有一个公网 IP 的服务器上

创建 `server.toml` 并按需调整。控制通道始终加密——它携带的是每个数据通道用来鉴权的凭证——所以两个文件都要带一对 Noise 密钥。用 `molehill --genkey` 生成一对,**私钥**留在服务端,**公钥**给客户端。
用 `molehill --gen-token` 生成共享 token,把它同时填进客户端条目的 `token` 与客户端 profile 的 `token`。

```toml
# server.toml
config_version = 2

[server]
# 动态注册的总开关:只有这里覆盖的端口才能被客户端占用
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333" # molehill 监听客户端连接的端口

# 必需:控制通道始终使用 Noise
[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # example key # security-scan:allow documentation example key

# 每个被授权客户端:来自 `molehill --genkey` 的 Noise 公钥,以及共享 token
[server.clients.nas]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # example key # security-scan:allow documentation example key
token = "use_a_secret_that_only_you_know" # 与该客户端共享的密钥 # security-scan:allow documentation placeholder
```

然后运行:

```bash
./molehill server.toml
```

2. 在 NAT 后面的主机上（你的 NAS）

创建 `client.toml` 并按需调整。

```toml
# client.toml
config_version = 2

# 本机的 Noise 私钥,来自 `molehill --genkey`
[client.identities.nas]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # example key # security-scan:allow documentation example key

# 这个客户端要拨的 profile:服务端地址、共享 token 与服务端公钥
[client.servers.edge]
control_addr = "myserver.com:2333" # 服务器的地址，端口必须和 `server.control.bind_addr` 中的端口一致
token = "use_a_secret_that_only_you_know" # 必须和服务端 `[server.clients.nas].token` 一致 # security-scan:allow documentation placeholder
identity = "nas"

[client.servers.edge.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # 服务端的公钥，来自 `molehill --genkey` # security-scan:allow documentation example key

[client.services.my_nas_ssh]
server = "edge"
local_addr = "127.0.0.1:22" # 需要被转发的服务地址
remote_bind_addr = "0.0.0.0:5202" # 在服务端暴露的公网地址
```

然后运行:

```bash
./molehill client.toml
```

启动时客户端会在服务端注册 `my_nas_ssh`，服务端按 `allow_ports` 校验端口并开始转发。在 `client.toml` 中增删服务会通过热重载即时生效——无需改动服务端配置。

3. 客户端连接 `myserver.com:2333`;访问 `myserver.com:5202` 的流量会被转发到 NAS 的 `22` 端口。

然后 `ssh -p 5202 myserver.com` 即可连到 NAS。

如果想把它作为后台服务运行,见
[systemd 单元](./docs/deployment.zh.md#systemd) 或
[容器部署](./docs/deployment.zh.md#容器)。

## 配置

`molehill` 会根据配置文件判断运行模式——server、client 或 transparent——也可以通过 `--server` / `--client` / `--transparent` 强制指定。完整的配置规范、日志与调优选项见[配置文档](./docs/configuration.zh.md);开箱即用的示例见[部署文档](./docs/deployment.zh.md#完整示例)。

## 部署

同一个二进制跑在两端；模式由配置文件决定：

```bash
./molehill server.toml   # 在公网服务器上
./molehill client.toml   # 在 NAT 后的设备上
```

可直接使用的配置示例、systemd 单元与容器配方见[部署文档](./docs/deployment.zh.md)，
其中也包含网络要求与部署安全说明。

## 文档

给部署和使用 molehill 的人：

- [配置文档](./docs/configuration.zh.md) — 完整的配置规范、日志和调优
- [部署文档](./docs/deployment.zh.md) — 可直接使用的配置、systemd 单元与容器配方
- [传输层](./docs/transport.zh.md) — Noise Protocol 配置
- [基准测试](./docs/benchmarks.zh.md) — 已发布数字是怎么测出来的、怎么读、怎么复现

给改动本仓库的人（贡献与治理类文档按决定只保留英文，见
[AGENTS.md](./AGENTS.md) §3):

- [检查门](./docs/checks.md) — 每个门运行什么、被拦住时怎么办
- [Lint 策略](./docs/lint-policy.md) — lint 级别与豁免规则
- [发布流程](./docs/release.md) — 发布机制、版本编号、测试构建
- [仓库结构](./docs/structure.md) — 仓库里每个文件的用途
- [构建指南](./docs/build-guide.md) — 构建定制、最小化二进制
- [内部原理](./docs/internals.md) — 控制通道和数据通道的工作原理
- [贡献指南](./CONTRIBUTING.md) — 环境搭建与工作流
- [安全策略](./SECURITY.md) — 漏洞报告
- [`HANDOFF.md`](./HANDOFF.md) — 当前工作状态与未决线索；已关闭的记录在 [`HANDOFF-archive.md`](./HANDOFF-archive.md)

## 开发

molehill 使用 Rust 编写（2024 edition）；`rust-toolchain.toml` 声明
`channel = "stable"` 并附带 clippy 与 rustfmt 组件 —— 不要硬编码版本号。
每个门运行什么、被拦住时怎么办，见[检查门](./docs/checks.md)。

```bash
just setup   # 激活 git hooks（core.hooksPath githooks）并安装检查工具
just check   # fmt / secrets / machete / docs / ruff(check + format) / clippy + audit / deny / outdated / test
just tag     # 发布审查（githooks/pre-tag）+ 创建本地 v* tag
```

molehill 是一个独立项目，最初从 [rathole](https://github.com/rapiz1/rathole) fork
而来；每个版本的变化见 [CHANGELOG.md](./CHANGELOG.md)，仓库规则见
[AGENTS.md](./AGENTS.md)。
