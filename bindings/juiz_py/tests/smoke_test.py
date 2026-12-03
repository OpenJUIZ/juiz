"""pip で入れた juiz コマンドのスモークテスト(issue #88)。

wheel をインストールした環境で実行する:

    python bindings/juiz_py/tests/smoke_test.py [juiz_examples_python のディレクトリ]

Python の Process を読み込んだ juiz を起動し、HTTP 経由で呼び出して結果を確かめたあと、
Ctrl+C(Windows では CTRL_BREAK_EVENT)で止まることを確かめる。
埋め込んだ管理画面が /ui/ で配信されることも確かめる(issue #117、wheel のビルド前に webui をビルドしておくこと)。
IPC ブローカー(--ipc)で起動し、ipc:// 経由でも呼び出せることを確かめる(issue #237)。
wheel に LAN の自動発見(feature naming-mdns)が入っていることも確かめる(docs/spec/naming.md §11.6、issue #621)。
wheel に OpenTelemetry(feature otel)が入っていることも、--otel で起動して確かめる(docs/spec/telemetry.md §3.3、issue #717)。
juiz_examples_python のディレクトリを渡すと、そのサンプル(Process と Container)も同じように動かす。
"""

import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

PORT = 18080
IPC_NAME = "juiz_py_smoke_test"
# OpenTelemetry の確かめ(check_otel)は、前の juiz の TIME_WAIT を待たないよう別のポートで起動する
OTEL_PORT = 18081

PROCESS = '''\
from juiz import juiz_process


@juiz_process
def increment_process_python(arg1: int = 0) -> int:
    return arg1 + 1
'''

CONF = f'''\
name: juiz_py_smoke_test
option:
  http_broker:
    start: true
    port: {PORT}
plugins:
  process_factories:
    increment_process_python:
      language: python
      path: "./process"
processes:
  - type_name: increment_process_python
    name: increment0
'''

def wait_for_port(port: int, timeout: float) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1):
                return
        except OSError:
            time.sleep(0.5)
    raise TimeoutError(f"juiz が {timeout} 秒以内にポート {port} で待ち受けを始めませんでした")


def wait_for_port_free(port: int, timeout: float) -> None:
    """前の juiz が使っていたポートを再び待ち受けられるようになるまで待つ。"""
    deadline = time.monotonic() + timeout
    while True:
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
                s.bind(("127.0.0.1", port))
                return
        except OSError:
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.5)


def check_webui(port: int) -> bool:
    """埋め込んだ管理画面が /ui/ で配信されているか(画面を埋め込まずにビルドすると案内ページになる)。"""
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/ui/", timeout=10) as res:
        body = res.read().decode("utf-8")
    if 'id="root"' not in body:
        print(f"/ui/ で管理画面が配信されていません:\n{body[:500]}", file=sys.stderr)
        return False
    # Windows の標準出力は cp1252 のことがあるので、成功時の表示は ASCII にする
    print("webui: /ui/ OK")
    return True


def run_case(juiz: str, cwd: str, conf: str, port: int, calls: list, webui: bool = False,
             server_args: list = (), env: dict = None, stderr=None) -> bool:
    """cwd で juiz -f conf -d を起動し、calls の各コマンドの出力に期待する文字列が含まれるか確かめてから止める。

    calls は (juiz のサブコマンドと引数のリスト, 出力に含まれるべき文字列) のリスト。
    webui が True なら管理画面の配信も確かめる。server_args は juiz の起動に足す引数。
    env は juiz の起動に足す環境変数、stderr は juiz の標準エラーの行き先(開いたファイル)。
    """
    print(f"--- {conf}")
    # 直前の juiz(別の Python の版で続けて動かしたときを含む)のソケットが TIME_WAIT に残ると
    # Linux では 60 秒ほど bind できないので、それより長く待つ(issue #100)
    wait_for_port_free(port, 90)
    kwargs = {}
    if os.name == "nt":
        kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
    if env is not None:
        kwargs["env"] = {**os.environ, **env}
    server = subprocess.Popen([juiz, "-f", conf, "-d", *server_args], cwd=cwd, stderr=stderr, **kwargs)
    try:
        wait_for_port(port, 60)
        if webui and not check_webui(port):
            return False
        for args, expected in calls:
            result = subprocess.run(
                [juiz, *args], cwd=cwd, check=True, capture_output=True, text=True,
            )
            print(result.stdout.strip())
            if expected not in result.stdout:
                print(f"juiz {' '.join(args)} の出力に {expected} が含まれていません", file=sys.stderr)
                return False

        server.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGINT)
        try:
            server.wait(timeout=15)
        except subprocess.TimeoutExpired:
            print("Ctrl+C で juiz が止まりませんでした", file=sys.stderr)
            return False
    finally:
        if server.poll() is None:
            server.kill()
            server.wait()
    return True


def run_examples(juiz: str, examples: str) -> bool:
    """juiz_examples_python のサンプルを README の手順どおりに動かす(ポートは 8000)。"""
    base = "http://127.0.0.1:8000"
    if not run_case(juiz, examples, "increment_process.conf", 8000, [
        (["process", "call", f"{base}/process/increment0::increment_process_python", '{"arg1": 3}', "-p"],
         "Value(4)"),
    ]):
        return False
    increment = f"{base}/container_process/increment0::example_container_python_increment:container0"
    get = f"{base}/container_process/get0::example_container_python_get:container0"
    return run_case(juiz, examples, "example_container.conf", 8000, [
        (["container-process", "call", increment, '{"arg1": 5}', "-p"], "Value(5)"),
        (["container-process", "call", get, "{}", "-p"], "Value(5)"),
    ])


def check_naming_mdns(juiz: str) -> bool:
    """juiz name list --lan が「feature が無い」と警告しないこと(wheel に naming-mdns が入っていること)"""
    result = subprocess.run([juiz, "name", "list", "--lan"], capture_output=True, text=True, timeout=60)
    if result.returncode != 0 or "built without the feature naming-mdns" in result.stderr:
        print(f"juiz name list --lan failed (code {result.returncode}):\n{result.stdout}{result.stderr}",
              file=sys.stderr)
        return False
    return True


def check_otel(juiz: str, work: str) -> bool:
    """--otel で起動すると OTLP の exporter を作ること(wheel に feature otel が入っていること)。

    collector は立てない。送れない警告は出てよい。止めるときの flush は 5 秒までで止まる(telemetry.md §4.6)。
    """
    with open(os.path.join(work, "otel.conf"), "w", encoding="utf-8") as f:
        f.write(CONF.replace(f"port: {PORT}", f"port: {OTEL_PORT}"))
    log_path = os.path.join(work, "otel.log")
    url = f"http://127.0.0.1:{OTEL_PORT}/process/increment0::increment_process_python"
    with open(log_path, "w", encoding="utf-8") as log:
        ok = run_case(juiz, work, "otel.conf", OTEL_PORT, [(["process", "call", url, '{"arg1": 3}', "-p"], "Value(4)")],
                      server_args=["--otel", "--otel-endpoint", "http://127.0.0.1:4317"],
                      env={"RUST_LOG": "info"}, stderr=log)
    with open(log_path, encoding="utf-8", errors="replace") as f:
        text = f.read()
    if not ok or "built without the feature otel" in text or "OpenTelemetry traces" not in text:
        print(f"juiz --otel did not start OpenTelemetry:\n{text[-2000:]}", file=sys.stderr)
        return False
    print("otel: OK")
    return True


def main() -> int:
    juiz = shutil.which("juiz")
    if juiz is None:
        print("juiz コマンドが見つかりません(wheel をインストールしてください)", file=sys.stderr)
        return 1
    subprocess.run([juiz, "--help"], check=True, stdout=subprocess.DEVNULL)
    if not check_naming_mdns(juiz):
        return 1

    with tempfile.TemporaryDirectory() as work:
        os.makedirs(os.path.join(work, "process"))
        with open(os.path.join(work, "process", "increment_process_python.py"), "w", encoding="utf-8") as f:
            f.write(PROCESS)
        with open(os.path.join(work, "smoke.conf"), "w", encoding="utf-8") as f:
            f.write(CONF)

        url = f"http://127.0.0.1:{PORT}/process/increment0::increment_process_python"
        ipc_url = f"ipc://{IPC_NAME}/process/increment0::increment_process_python"
        calls = [
            (["process", "call", url, '{"arg1": 3}', "-p"], "Value(4)"),
            (["-s", f"ipc://{IPC_NAME}", "process", "call", ipc_url, '{"arg1": 3}', "-p"], "Value(4)"),
        ]
        if not run_case(juiz, work, "smoke.conf", PORT, calls, webui=True, server_args=["--ipc", IPC_NAME]):
            return 1
        if not check_otel(juiz, work):
            return 1

    if len(sys.argv) > 1 and not run_examples(juiz, sys.argv[1]):
        return 1

    print("OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
