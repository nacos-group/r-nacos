#!/usr/bin/env python3
"""
run_prometheus_sd_test.py —— 启动 Prometheus SD 集成测试所需实例并执行测试

自动完成:
1. cargo build 编译 rnacos(如 debug 二进制不存在)
2. 启动默认实例(不设置 RNACOS_PROMETHEUS_METRICS_ENABLE, http=18848 grpc=19848 console=20848), 用于用例C1
3. 启动 SD 实例(RNACOS_PROMETHEUS_METRICS_ENABLE=true, 鉴权关闭, http=28848 grpc=29848 console=30848), 用于用例C2-C4
4. 启动 SD+鉴权实例(RNACOS_PROMETHEUS_METRICS_ENABLE=true + RNACOS_ENABLE_OPEN_API_AUTH=true, http=38848 grpc=39848 console=40848), 用于用例C5
5. 执行 prometheus_sd_test.py 全量用例(C1-C5)
6. 停止实例并清理临时数据目录

数据目录: integration_tests/test_data/prometheus_sd/
"""

import platform
import shutil
import subprocess
import sys
import time
from pathlib import Path

import requests

SCRIPT_DIR = Path(__file__).parent.absolute()
SYSTEM = platform.system().lower()
RNACOS_ROOT_DIR = SCRIPT_DIR.parent.parent
RNACOS_BIN = RNACOS_ROOT_DIR.joinpath("target", "debug", ("rnacos.exe" if SYSTEM == "windows" else "rnacos"))
BUILD_CMD = "cargo build"
WORK_DIR = SCRIPT_DIR.parent.joinpath("test_data", "prometheus_sd")
TEST_SCRIPT = SCRIPT_DIR.joinpath("prometheus_sd_test.py")

DEFAULT_HTTP_PORT = 18848
SD_HTTP_PORT = 28848
AUTH_HTTP_PORT = 38848

PROCS = []


def start_instance(name: str, http_port: int, extra_env: dict, db_dir: Path, log_path: Path):
    env_lines = [
        f"RNACOS_HTTP_PORT={http_port}",
        f"RNACOS_DATA_DIR={db_dir}",
        "RNACOS_RAFT_NODE_ID=1",
        "RNACOS_RAFT_AUTO_INIT=true",
        "RNACOS_ENABLE_NO_AUTH_CONSOLE=true",
    ]
    for key, value in extra_env.items():
        env_lines.append(f"{key}={value}")
    env_path = WORK_DIR / f"env_{name}"
    env_path.write_text("\n".join(env_lines) + "\n", encoding="utf-8")
    log_fp = log_path.open("w", encoding="utf-8")
    proc = subprocess.Popen([str(RNACOS_BIN), "-e", str(env_path)], stdout=log_fp, stderr=subprocess.STDOUT)
    PROCS.append(proc)
    return proc


def wait_ready(base_url: str, timeout_seconds: int = 60) -> bool:
    deadline = time.time() + timeout_seconds
    while time.time() < deadline:
        try:
            resp = requests.get(f"{base_url}/health", timeout=2)
            if resp.status_code == 200:
                return True
        except requests.RequestException:
            pass
        time.sleep(1)
    return False


def stop_all():
    for proc in PROCS:
        if proc.poll() is None:
            proc.terminate()
    deadline = time.time() + 10
    for proc in PROCS:
        while proc.poll() is None and time.time() < deadline:
            time.sleep(0.2)
        if proc.poll() is None:
            proc.kill()
    PROCS.clear()


def main():
    if not RNACOS_BIN.exists():
        print("rnacos binary not found, building...")
        ret = subprocess.run(BUILD_CMD, shell=True, cwd=RNACOS_ROOT_DIR).returncode
        if ret != 0 or not RNACOS_BIN.exists():
            print("cargo build failed", file=sys.stderr)
            return 1

    if WORK_DIR.exists():
        shutil.rmtree(WORK_DIR, ignore_errors=True)
    WORK_DIR.mkdir(parents=True, exist_ok=True)

    exit_code = 1
    try:
        print("Starting default instance (RNACOS_PROMETHEUS_METRICS_ENABLE unset) ...")
        start_instance(
            "default",
            DEFAULT_HTTP_PORT,
            {},
            WORK_DIR / "db_default",
            WORK_DIR / "default.log",
        )
        print("Starting sd instance (RNACOS_PROMETHEUS_METRICS_ENABLE=true) ...")
        start_instance(
            "sd",
            SD_HTTP_PORT,
            {"RNACOS_PROMETHEUS_METRICS_ENABLE": "true"},
            WORK_DIR / "db_sd",
            WORK_DIR / "sd.log",
        )
        print("Starting sd+auth instance (RNACOS_PROMETHEUS_METRICS_ENABLE=true + RNACOS_ENABLE_OPEN_API_AUTH=true) ...")
        start_instance(
            "sd_auth",
            AUTH_HTTP_PORT,
            {
                "RNACOS_PROMETHEUS_METRICS_ENABLE": "true",
                "RNACOS_ENABLE_OPEN_API_AUTH": "true",
            },
            WORK_DIR / "db_sd_auth",
            WORK_DIR / "sd_auth.log",
        )

        if not wait_ready(f"http://127.0.0.1:{DEFAULT_HTTP_PORT}"):
            print("default instance not ready, check log:", WORK_DIR / "default.log", file=sys.stderr)
            return 1
        if not wait_ready(f"http://127.0.0.1:{SD_HTTP_PORT}"):
            print("sd instance not ready, check log:", WORK_DIR / "sd.log", file=sys.stderr)
            return 1
        if not wait_ready(f"http://127.0.0.1:{AUTH_HTTP_PORT}"):
            print("sd+auth instance not ready, check log:", WORK_DIR / "sd_auth.log", file=sys.stderr)
            return 1
        print("instances are ready\n")

        ret = subprocess.run([sys.executable, str(TEST_SCRIPT)])
        exit_code = ret.returncode
    finally:
        print("\nStopping instances ...")
        stop_all()
        print(f"(data & logs kept at {WORK_DIR})")
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
