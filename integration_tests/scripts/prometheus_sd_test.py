#!/usr/bin/env python3
"""
Prometheus SD (HTTP Service Discovery) Integration Test

Validates the three Prometheus SD endpoints (`/nacos/prometheus*`) against
real r-nacos instances, covering the switch behavior, target/label assembly,
namespace/service filtering and the Basic Auth behavior.

Prerequisites
=============
Case C1 needs a default instance (RNACOS_PROMETHEUS_METRICS_ENABLE unset,
auth disabled) to verify the SD routes are NOT registered (404).

Case C2-C4 need an SD-enabled instance (RNACOS_PROMETHEUS_METRICS_ENABLE=true,
auth disabled) with test instances registered through the open API.

Case C5 needs an SD + auth instance (RNACOS_PROMETHEUS_METRICS_ENABLE=true,
RNACOS_ENABLE_OPEN_API_AUTH=true) initialized with the default admin account
(admin/admin).

Use `run_prometheus_sd_test.py` to start/stop the three instances and run
this script automatically.
"""

import base64
import json
import os
import sys
import time

import requests

# ---------------------------------------------------------------------------
# Config
# ---------------------------------------------------------------------------

DEFAULT_HTTP_BASE = os.environ.get("PROM_SD_DEFAULT_HTTP", "http://127.0.0.1:18848")
SD_HTTP_BASE = os.environ.get("PROM_SD_ENABLED_HTTP", "http://127.0.0.1:28848")
AUTH_HTTP_BASE = os.environ.get("PROM_SD_AUTH_HTTP", "http://127.0.0.1:38848")

ADMIN_USER = os.environ.get("PROM_SD_ADMIN_USER", "admin")
ADMIN_PASSWORD = os.environ.get("PROM_SD_ADMIN_PASSWORD", "admin")

TIMEOUT = 10


def unique_id(prefix):
    return f"{prefix}_{int(time.time() * 1000)}"


# ---------------------------------------------------------------------------
# Check harness
# ---------------------------------------------------------------------------


class Check:
    def __init__(self):
        self.passed = 0
        self.failed = 0
        self.failures = []

    def check(self, name, cond, detail=""):
        if cond:
            self.passed += 1
            print(f"  ✅ {name}")
        else:
            self.failed += 1
            self.failures.append(f"{name} {detail}")
            print(f"  ❌ {name} {detail}")
        return cond

    def sub(self, other: "Check"):
        self.passed += other.passed
        self.failed += other.failed
        self.failures.extend(other.failures)


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def register_instance(
    http_base,
    service_name,
    ip,
    port,
    namespace_id="public",
    group_name="DEFAULT_GROUP",
    cluster_name="DEFAULT",
    metadata=None,
    headers=None,
):
    """Register a persistent instance (ephemeral=false) so it stays in the
    registry without heartbeats during the test run."""
    params = {
        "serviceName": service_name,
        "ip": ip,
        "port": port,
        "namespaceId": namespace_id,
        "groupName": group_name,
        "clusterName": cluster_name,
        "ephemeral": "false",
        "weight": 1,
    }
    if metadata is not None:
        params["metadata"] = json.dumps(metadata)
    return requests.post(
        f"{http_base}/nacos/v1/ns/instance",
        params=params,
        headers=headers,
        timeout=TIMEOUT,
    )


def get_sd(http_base, path="", **kwargs):
    return requests.get(f"{http_base}/nacos/prometheus{path}", timeout=TIMEOUT, **kwargs)


def find_entry_by_target(entries, target):
    for entry in entries:
        if entry.get("targets") == [target]:
            return entry
    return None


def login_token(http_base):
    resp = requests.post(
        f"{http_base}/nacos/v1/auth/users/login",
        data={"username": ADMIN_USER, "password": ADMIN_PASSWORD},
        timeout=TIMEOUT,
    )
    resp.raise_for_status()
    token = resp.json().get("accessToken")
    if not token or token == "AUTH_DISABLED":
        raise RuntimeError(f"login failed: {resp.text}")
    return token


# ---------------------------------------------------------------------------
# Cases
# ---------------------------------------------------------------------------


def case_c1_default_disabled(check: Check):
    """默认实例(未开启SD开关)不注册SD路由：三个SD路径404，既有接口回归200"""
    print(f"\n=== C1: SD disabled by default (default instance {DEFAULT_HTTP_BASE}) ===")

    for path in [
        "",
        "/namespaceId/public",
        "/namespaceId/public/service/demo-svc",
    ]:
        resp = get_sd(DEFAULT_HTTP_BASE, path)
        check.check(
            f"GET /nacos/prometheus{path} -> 404",
            resp.status_code == 404,
            f"got {resp.status_code}",
        )

    resp = requests.get(
        f"{DEFAULT_HTTP_BASE}/nacos/v1/ns/instance/list",
        params={"serviceName": "demo-svc", "namespaceId": "public"},
        timeout=TIMEOUT,
    )
    check.check(
        "GET /nacos/v1/ns/instance/list -> 200 (existing api regression)",
        resp.status_code == 200,
        f"got {resp.status_code}",
    )


def case_c2_full_api(check: Check):
    """开启SD后全量接口返回全部命名空间实例，校验targets与labels组装"""
    print(f"\n=== C2: full SD api (sd instance {SD_HTTP_BASE}) ===")

    resp = register_instance(SD_HTTP_BASE, "demo-svc", "10.0.0.1", 8080)
    check.check("register instance1 (public, no metadata)", resp.status_code == 200, resp.text)
    resp = register_instance(
        SD_HTTP_BASE,
        "demo-svc",
        "10.0.0.2",
        9090,
        namespace_id="custom-ns",
        cluster_name="C1",
        metadata={"app.name": "demo", "region-east": "hz"},
    )
    check.check("register instance2 (custom-ns, with metadata)", resp.status_code == 200, resp.text)

    resp = get_sd(SD_HTTP_BASE)
    if not check.check("GET /nacos/prometheus -> 200", resp.status_code == 200, f"got {resp.status_code}"):
        return
    content_type = resp.headers.get("Content-Type", "")
    check.check(
        "Content-Type is application/json",
        content_type.startswith("application/json"),
        f"got {content_type}",
    )

    try:
        entries = resp.json()
        is_bare_array = isinstance(entries, list)
    except ValueError:
        entries = None
        is_bare_array = False
    check.check("body is a bare JSON array (no code wrapper)", is_bare_array)
    if not is_bare_array:
        check.check("array has 2 entries", False, f"body={resp.text[:200]}")
        return

    check.check("array has 2 entries", len(entries) == 2, f"got {len(entries)}")
    check.check(
        "every entry has targets(list) and labels(object)",
        all(
            isinstance(e.get("targets"), list) and isinstance(e.get("labels"), dict)
            for e in entries
        ),
    )

    entry1 = find_entry_by_target(entries, "10.0.0.1:8080")
    if check.check("entry for 10.0.0.1:8080 exists", entry1 is not None):
        labels1 = entry1["labels"]
        check.check(
            'labels["__meta_clusterName"] == "DEFAULT"',
            labels1.get("__meta_clusterName") == "DEFAULT",
            f"got {labels1.get('__meta_clusterName')}",
        )
        check.check(
            'labels["__custom_metadata"] == "false"',
            labels1.get("__custom_metadata") == "false",
            f"got {labels1.get('__custom_metadata')}",
        )

    entry2 = find_entry_by_target(entries, "10.0.0.2:9090")
    if check.check("entry for 10.0.0.2:9090 exists", entry2 is not None):
        labels2 = entry2["labels"]
        check.check(
            'labels["__meta_clusterName"] == "C1"',
            labels2.get("__meta_clusterName") == "C1",
            f"got {labels2.get('__meta_clusterName')}",
        )
        check.check(
            'labels["__custom_metadata"] == "true"',
            labels2.get("__custom_metadata") == "true",
            f"got {labels2.get('__custom_metadata')}",
        )
        check.check(
            'metadata normalized: labels["app_name"] == "demo"',
            labels2.get("app_name") == "demo",
            f"got {labels2.get('app_name')}",
        )
        check.check(
            'metadata normalized: labels["region_east"] == "hz"',
            labels2.get("region_east") == "hz",
            f"got {labels2.get('region_east')}",
        )
        check.check(
            'raw keys "app.name"/"region-east" not present',
            "app.name" not in labels2 and "region-east" not in labels2,
        )


def case_c3_namespace_api(check: Check):
    """命名空间级接口按namespaceId过滤，不存在的命名空间返回空数组"""
    print(f"\n=== C3: namespace-level SD api (sd instance {SD_HTTP_BASE}) ===")

    resp = get_sd(SD_HTTP_BASE, "/namespaceId/custom-ns")
    if check.check("GET /namespaceId/custom-ns -> 200", resp.status_code == 200, f"got {resp.status_code}"):
        entries = resp.json()
        check.check(
            'custom-ns has 1 entry with targets ["10.0.0.2:9090"]',
            isinstance(entries, list)
            and len(entries) == 1
            and entries[0].get("targets") == ["10.0.0.2:9090"],
            f"got {entries}",
        )

    resp = get_sd(SD_HTTP_BASE, "/namespaceId/public")
    if check.check("GET /namespaceId/public -> 200", resp.status_code == 200, f"got {resp.status_code}"):
        entries = resp.json()
        check.check(
            'public has 1 entry with targets ["10.0.0.1:8080"]',
            isinstance(entries, list)
            and len(entries) == 1
            and entries[0].get("targets") == ["10.0.0.1:8080"],
            f"got {entries}",
        )

    resp = get_sd(SD_HTTP_BASE, "/namespaceId/not-exist-ns")
    if check.check("GET /namespaceId/not-exist-ns -> 200", resp.status_code == 200, f"got {resp.status_code}"):
        check.check("not-exist-ns body is []", resp.text.strip() == "[]", f"got {resp.text!r}")


def case_c4_service_api(check: Check):
    """服务级接口按'命名空间+服务'过滤，跨group同名服务一并返回，空结果为[]"""
    print(f"\n=== C4: service-level SD api (sd instance {SD_HTTP_BASE}) ===")

    resp = register_instance(
        SD_HTTP_BASE,
        "demo-svc",
        "10.0.0.3",
        7070,
        namespace_id="custom-ns",
        group_name="GRAY",
    )
    check.check("register instance3 (custom-ns, GRAY group)", resp.status_code == 200, resp.text)

    resp = get_sd(SD_HTTP_BASE, "/namespaceId/custom-ns/service/demo-svc")
    if check.check(
        "GET /namespaceId/custom-ns/service/demo-svc -> 200", resp.status_code == 200, f"got {resp.status_code}"
    ):
        entries = resp.json()
        targets = set()
        if isinstance(entries, list):
            targets = {t for e in entries for t in e.get("targets", [])}
        check.check(
            "cross-group same-name service returns 2 entries",
            isinstance(entries, list) and len(entries) == 2,
            f"got {len(entries) if isinstance(entries, list) else entries}",
        )
        check.check(
            'targets == {"10.0.0.2:9090", "10.0.0.3:7070"}',
            targets == {"10.0.0.2:9090", "10.0.0.3:7070"},
            f"got {sorted(targets)}",
        )

    resp = get_sd(SD_HTTP_BASE, "/namespaceId/custom-ns/service/not-exist-svc")
    if check.check(
        "GET /namespaceId/custom-ns/service/not-exist-svc -> 200", resp.status_code == 200, f"got {resp.status_code}"
    ):
        check.check("not-exist-svc body is []", resp.text.strip() == "[]", f"got {resp.text!r}")

    resp = get_sd(SD_HTTP_BASE, "/namespaceId/public/service/demo-svc")
    if check.check(
        "GET /namespaceId/public/service/demo-svc -> 200", resp.status_code == 200, f"got {resp.status_code}"
    ):
        entries = resp.json()
        check.check(
            "namespace isolation: public/demo-svc has 1 entry",
            isinstance(entries, list) and len(entries) == 1,
            f"got {len(entries) if isinstance(entries, list) else entries}",
        )


def case_c5_auth(check: Check):
    """鉴权开启实例：无凭证403、Basic Auth正确/错误凭证、Bearer与query accessToken兼容、其它open API仍拦截"""
    print(f"\n=== C5: auth behavior (auth instance {AUTH_HTTP_BASE}) ===")

    token = login_token(AUTH_HTTP_BASE)
    check.check("login admin to get accessToken", bool(token))

    resp = register_instance(
        AUTH_HTTP_BASE,
        "auth-svc",
        "10.1.0.1",
        6060,
        headers={"accessToken": token},
    )
    check.check("register instance on auth instance", resp.status_code == 200, resp.text)

    # 无凭证 -> 403，响应体为JSON且不含SD数据
    resp = get_sd(AUTH_HTTP_BASE)
    body_is_json = False
    try:
        body_json = resp.json()
        body_is_json = True
    except ValueError:
        body_json = None
    check.check(
        "no credential -> 403",
        resp.status_code == 403,
        f"got {resp.status_code}",
    )
    check.check(
        "403 body is json and contains no SD data",
        body_is_json and isinstance(body_json, dict) and "targets" not in json.dumps(body_json),
        f"got {resp.text[:120]}",
    )

    # 正确 Basic Auth -> 200
    basic_ok = base64.b64encode(f"{ADMIN_USER}:{ADMIN_PASSWORD}".encode()).decode()
    resp = get_sd(AUTH_HTTP_BASE, headers={"Authorization": f"Basic {basic_ok}"})
    entries_ok = None
    if check.check(
        "valid Basic auth -> 200", resp.status_code == 200, f"got {resp.status_code} {resp.text[:120]}"
    ):
        try:
            entries_ok = resp.json()
        except ValueError:
            pass
    check.check(
        "valid Basic auth returns SD array with registered instance",
        isinstance(entries_ok, list)
        and find_entry_by_target(entries_ok, "10.1.0.1:6060") is not None,
        f"got {resp.text[:200]}",
    )

    # 错误密码 Basic Auth -> 403
    basic_bad = base64.b64encode(f"{ADMIN_USER}:wrong-pass".encode()).decode()
    resp = get_sd(AUTH_HTTP_BASE, headers={"Authorization": f"Basic {basic_bad}"})
    check.check(
        "wrong Basic auth password -> 403",
        resp.status_code == 403,
        f"got {resp.status_code}",
    )

    # Bearer accessToken 兼容 -> 200
    resp = get_sd(AUTH_HTTP_BASE, headers={"Authorization": f"Bearer {token}"})
    check.check(
        "Bearer accessToken -> 200",
        resp.status_code == 200,
        f"got {resp.status_code}",
    )

    # query accessToken 兼容 -> 200
    resp = get_sd(AUTH_HTTP_BASE, params={"accessToken": token})
    check.check(
        "query accessToken -> 200",
        resp.status_code == 200,
        f"got {resp.status_code}",
    )

    # 对照：其它 open API 无凭证仍被拦截
    resp = requests.get(
        f"{AUTH_HTTP_BASE}/nacos/v1/ns/instance/list",
        params={"serviceName": "auth-svc", "namespaceId": "public"},
        timeout=TIMEOUT,
    )
    check.check(
        "other open api without credential still 403",
        resp.status_code == 403,
        f"got {resp.status_code}",
    )


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------


def main():
    check = Check()

    print("Prometheus SD Integration Test")
    print(f"  default instance (sd off): {DEFAULT_HTTP_BASE}")
    print(f"  sd instance (auth off)   : {SD_HTTP_BASE}")
    print(f"  sd+auth instance         : {AUTH_HTTP_BASE}")

    try:
        for base in (DEFAULT_HTTP_BASE, SD_HTTP_BASE, AUTH_HTTP_BASE):
            requests.get(f"{base}/health", timeout=TIMEOUT).raise_for_status()
    except requests.RequestException as e:
        print(f"❌ setup failed: {e}")
        print("   start the instances with run_prometheus_sd_test.py first")
        return 1

    case_c1_default_disabled(check)
    case_c2_full_api(check)
    case_c3_namespace_api(check)
    case_c4_service_api(check)
    case_c5_auth(check)

    print("\n=== Summary ===")
    print(f"passed: {check.passed}, failed: {check.failed}")
    if check.failed:
        print("failed checks:")
        for failure in check.failures:
            print(f"  - {failure}")
        return 1
    print("✅ all checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
