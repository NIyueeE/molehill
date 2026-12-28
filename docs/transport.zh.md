# 传输

控制通道始终使用 Noise，而且只有一种握手：
**Noise_KK_25519_ChaChaPoly_BLAKE2s**。KK 双向认证——客户端知道服务端的静态
公钥,服务端也知道客户端的——所以中间人无法冒充任何一端,配置里也没有可选的
匿名套件。这次匹配就是全部授权:服务端只在客户端的静态公钥是某个
`[server.clients.<name>]` 条目时才接受它,控制面没有共享 token。会话的每一条记录——控制流量与 TCP 通道的数据都一样——随后用
**AES-256-GCM** 封装,密钥由该握手派生;握手负责认证,它自己的密码只在每次
会话跑一次。本页讲密钥、唯一的数据加密开关,以及按 profile 和 L3 的覆盖。v1.0 到
v1.1 的配置迁移见[配置](configuration.zh.md#从-v10-迁移到-v11)。

## Noise 协议

[Noise 协议](http://noiseprotocol.org/noise.html)用 X25519 密钥加密连接，不需要 PKI。
每次握手都是新的，因此每条连接派生出自己的密钥。

### 生成密钥对

在每台主机上运行 `molehill --genkey`,它会打印 X25519 私钥与对应公钥:

```sh
$ molehill --genkey
Private Key:
cQ/vwIqNPJZmuM/OikglzBo/+jlYGrOt9i0k5h5vn1Q=

Public Key:
GQYTKSbWLBUSZiGfdWPSgek9yoOuaiwGD/GIX8Z1kkE=
```

(不要使用来自互联网的密钥对,包括上面这一对。)每台主机保留自己的私钥,写
**对方**的公钥。

```toml
# 服务端
[server.noise]
private_key = "服务端的私钥"

[server.clients.laptop]
public_key = "客户端的公钥"

# 客户端
[client.identities.host]
private_key = "客户端的私钥"

[client.servers.edge.noise]
public_key = "服务端的公钥"
```

两把密钥都必填,且都必须解码为 32 字节,否则守护进程拒绝启动并点名该块与该键。
客户端把私钥放在 `[client.identities.<name>]`,把服务端公钥放在服务端 profile 的
`[client.servers.<name>.noise]`。同一对密钥也用于数据面,所以通常每台主机一对密钥。

### 固定握手

没有 `pattern` 键,没有 `psk` / `psk_location`,没有
`resume`,也没有拨号代理。所有构建都用 KK + ChaCha20-Poly1305 +
BLAKE2s;仍写这些键的配置会被拒绝,并给出替代写法(或说明没有替代)。BLAKE2s
与 ChaCha20-Poly1305 只在一次性握手中运行;会话记录使用 AES-256-GCM。

### 控制通道与数据通道

控制通道始终用客户端密钥对加密。它发布数据通道认证所用的会话 nonce,明文
控制段等于把该凭证交给路径上的所有人;服务端会在连接到达时拒绝明文控制通道。

**数据通道**由服务端 profile 上的 `data_enable` 决定:

- `true`(客户端默认)保护每一条数据通道。TCP 隧道与直连通道包进同一个
  KK 记录流;mhd 上的流用它所属车道那次握手派生的密钥密封,而那次握手只由该车道的
  第一条流承担。两端为每个字节支付密码学 CPU,路径上学不到转发载荷的任何信息;
  在 mhd 载体上前向保密以车道为单位,而不是以连接为单位。
- `false` 让数据通道走明文。此时访客自己的 TLS/SSH 就是端到端保护,
  这一跳不再为第二次加密花 CPU。控制通道无论如何都是加密的。

```toml
[client.servers.edge.noise]
public_key = "服务端的公钥"
data_enable = false # 该 profile 的数据通道走明文;控制通道仍为 KK
```

服务端不需要开关:它在同一个监听器上接受选择 `data_enable = false` 的客户端的
明文数据通道,以及其他客户端的 Noise 数据通道。

### 按 profile 覆盖

服务端 profile 拥有自己的数据加密开关与服务端公钥。服务没有自己的 Noise 表:
它用 `server = "<名称>"` 指名一个 profile,密钥对与 `data_enable` 都来自那个
profile。要让某个服务用另一套密钥或开关,就给它另一个 profile:

```toml
[client.servers.flat]
control_addr = "example.com:2333"
identity = "host"
[client.servers.flat.noise]
public_key = "example.com 的公钥"
data_enable = false # 该 profile 的数据通道走明文

[client.servers.region-b]
control_addr = "region-b.example.com:2333"
identity = "region-b-host"
[client.servers.region-b.noise]
public_key = "region-b 的公钥"
```

密钥对是会话的身份:指名同一主机身份与同一服务端的 profile 上的服务共用一条
控制连接,不同的密钥对得到自己的会话。单靠 `data_enable` 永远不会拆分会话,但会
拆分数据面:同一会话中要求不同数据加密方式的服务各自拥有隧道池,所以无论哪个
服务先启动,profile 的 `data_enable` 都会生效。

### 透明(L3)客户端

L3 客户端把同样的三个键写在 `[transparent.noise]` 下。它的控制通道是 KK;
lane 默认**明文**(`data_enable = false`),因为 lane 承载的是访客自己的
IP 包,访客的 TLS 就是端到端保护:

```toml
[transparent.noise]
private_key = "客户端的私钥"
public_key = "服务端的公钥"
data_enable = false

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"

[transparent.claims.web.noise]
data_enable = true                 # 只加密这个 claim 的 lane
```

claim 也可以覆盖密钥对去连第二台服务器;未设置的字段继承
`[transparent.noise]`。

### 迁移

v1.0 的客户端级 `[client.noise]` 已移除。加上 `config_version = 2`,把
`private_key` 挪进一个 `[client.identities.<name>]` 条目,把服务端的
`public_key`、`data_enable` 与地址挪进一个 `[client.servers.<name>]` profile,
并给每个服务写 `server = "<名称>"`。服务端这边,`[server.noise]` 只保留
`private_key`,每个客户端的公钥挪进它自己的 `[server.clients.<name>]` 条目。
控制面的 token 字段也已移除:服务端 profile 没有 `token`,`[server.clients.<name>]`
条目没有 `token` 或 `previous_token`,`[transparent]` 没有 `default_token`,
认领也没有 `token`——上面的密钥就是认证,唯一留下的 token 是状态 API 的。
`[transparent]` 同样需要 `config_version = 2`。完整映射见
[从 v1.0 迁移到 v1.1](configuration.zh.md#从-v10-迁移到-v11)。
