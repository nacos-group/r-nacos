# Prometheus SD 服务发现

Prometheus SD(HTTP Service Discovery) 是 Prometheus 的服务发现机制之一。Prometheus 周期性调用 SD 提供方的 HTTP 接口，获取抓取目标(targets)及其 labels，实现抓取目标的自动发现与更新。

r-nacos 提供 Prometheus SD 接口能力，协议与 Java Nacos 的 Prometheus SD 对齐（参考官方文档 [use-nacos-prometheus-sd](https://nacos-group.github.io/docs/v3.1/ecology/use-nacos-prometheus-sd/)）。开启后，Prometheus 可以自动发现注册在 r-nacos 上的微服务端点，并抓取它们的 metrics 数据。

## 功能开关

Prometheus SD 功能默认关闭，通过独立的环境变量开启：

| 参数KEY|内容描述|默认值|示例|
|--|--|--|--|
|RNACOS_PROMETHEUS_METRICS_ENABLE|是否开启Prometheus SD服务发现接口|false|true|

开启方式：

```shell
RNACOS_PROMETHEUS_METRICS_ENABLE=true ./rnacos
```

说明：

+ 功能默认关闭；关闭时 r-nacos 不注册任何 SD 接口，访问 `/nacos/prometheus*` 路径返回404。
+ 取值为 `false` 或其它非法值时视为关闭。
+ 该开关与内部监控指标开关 `RNACOS_ENABLE_METRICS`（`/nacos/metrics` 指标导出接口）相互独立，互不影响。
+ 对应 Java Nacos 的配置项 `nacos.prometheus.metrics.enabled`。
+ 修改配置后需要重启服务生效。
+ 集群部署时每个节点独立提供 SD 接口，Prometheus 侧可配置任一节点（或多个节点）的地址。

## 接口说明

开启功能后，r-nacos 提供3个只读的 HTTP SD 接口（对齐 Java Nacos 接口定义，前缀 `/nacos/prometheus`）：

|接口|路径|说明|
|--|--|--|
|全量接口|`GET /nacos/prometheus`|返回所有命名空间下所有服务的实例|
|命名空间级接口|`GET /nacos/prometheus/namespaceId/{namespaceId}`|返回指定命名空间下所有服务的实例|
|服务级接口|`GET /nacos/prometheus/namespaceId/{namespaceId}/service/{service}`|返回指定命名空间下指定服务的实例|

接口行为说明：

+ 接口只有路径参数，没有 query 参数。
+ `namespaceId` 传空时按默认命名空间 `public` 处理。
+ 响应为裸 JSON 数组（HTTP SD 协议格式），`Content-Type` 为 `application/json`；无匹配实例时返回 `[]`。
+ 每个实例对应一个 SD 条目，`targets` 为单元素数组，格式为 `ip:port`。
+ 输出服务的全部实例，不按健康状态(healthy)或启用状态(enabled)过滤，与 Java Nacos 行为一致。
+ 服务级接口按不带 group 前缀的服务名精确匹配；同一服务注册在多个分组(group)下时，各分组的实例都会输出。

### 注册示例

先通过 nacos open api 注册两个服务实例（一个带自定义元数据，一个不带）：

```shell
curl -X POST 'http://127.0.0.1:8848/nacos/v1/ns/instance' -d 'port=8000&healthy=true&ip=192.168.1.11&weight=1.0&serviceName=nacos.test.001&groupName=foo&metadata={"app.name":"foo","meta-tag":"v1"}'

curl -X POST 'http://127.0.0.1:8848/nacos/v1/ns/instance' -d 'port=8000&healthy=true&ip=192.168.1.12&weight=1.0&serviceName=nacos.test.001&groupName=foo'
```

### 返回示例

请求服务级接口：

```shell
curl 'http://127.0.0.1:8848/nacos/prometheus/namespaceId/public/service/nacos.test.001'
```

带自定义元数据的实例返回：

```json
[
  {
    "targets": ["192.168.1.11:8000"],
    "labels": {
      "__meta_clusterName": "DEFAULT",
      "__custom_metadata": "true",
      "app_name": "foo",
      "meta_tag": "v1"
    }
  }
]
```

未填写自定义元数据的实例，`__custom_metadata` 为 `false`：

```json
[
  {
    "targets": ["192.168.1.12:8000"],
    "labels": {
      "__meta_clusterName": "DEFAULT",
      "__custom_metadata": "false"
    }
  }
]
```

labels 字段说明：

|label|说明|
|--|--|
|`__meta_clusterName`|固定label，实例所属集群名，默认集群为 `DEFAULT`；字段名大小写与 Java Nacos 保持一致|
|`__custom_metadata`|固定label，实例注册时是否填写了自定义元数据，取值 `true` / `false`|
|其它label|实例元数据键值对全量输出，键中的 `.` 与 `-` 会替换为 `_`（对齐 Java Nacos 行为）|

注：实例元数据的键归一化后如果与固定label（`__meta_clusterName`、`__custom_metadata`）同名，固定label优先，对应的元数据键不会输出。

## 鉴权说明

+ Open API 鉴权关闭时（`RNACOS_ENABLE_OPEN_API_AUTH=false`，默认），SD 接口允许匿名访问，Prometheus 可直接拉取。
+ Open API 鉴权开启时（`RNACOS_ENABLE_OPEN_API_AUTH=true`）：
    + SD 接口支持 HTTP Basic Auth 认证，用户为 r-nacos 控制台用户体系中的用户；Prometheus 的 scrape 配置原生支持 `basic_auth` 方式传递用户名密码。
    + 同时兼容现有的 Bearer token / accessToken 凭证，与现有 client SDK 行为一致。
    + 未携带凭证或校验失败时返回403，不返回 SD 数据。

对应 Java Nacos 的鉴权模型：SD 接口使用独立的 Basic Auth 过滤器链，鉴权总开关关闭时匿名放行。

## Prometheus 配置示例

最小配置（鉴权关闭时）：

```yaml
scrape_configs:
  - job_name: 'nacos-sd'
    http_sd_configs:
      - url: 'http://127.0.0.1:8848/nacos/prometheus'
        refresh_interval: 15s
```

开启 Open API 鉴权后，需要在 Prometheus 侧配置 `basic_auth`（用户名为 r-nacos 控制台用户）：

```yaml
scrape_configs:
  - job_name: 'nacos-sd'
    http_sd_configs:
      - url: 'http://127.0.0.1:8848/nacos/prometheus'
        refresh_interval: 15s
        basic_auth:
          username: 'admin'
          password: 'admin'
```

也可以按命名空间、服务粒度配置多个 SD 任务：

```yaml
scrape_configs:
  - job_name: 'nacos-sd-public'
    http_sd_configs:
      - url: 'http://127.0.0.1:8848/nacos/prometheus/namespaceId/public'

  - job_name: 'nacos-sd-test-service'
    http_sd_configs:
      - url: 'http://127.0.0.1:8848/nacos/prometheus/namespaceId/public/service/nacos.test.001'
```
