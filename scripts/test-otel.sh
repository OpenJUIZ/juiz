#!/usr/bin/env bash
# OpenTelemetry (juiz_core / juiz_app の feature otel・otel-http、docs/spec/telemetry.md) のテストを、
# 手元と CI で同じ手順で実行する。
#
# juiz_app は既定で feature otel を入れる (telemetry.md §3.3、issue #717) ので、ワークスペースをまとめてビルドする
# scripts/test.sh では juiz_core にも otel が入る。feature が無いときのテスト (何もしない版) はここの 0. で回す。
# CI では test-linux.yml の otel ジョブがこれを実行する (issue #711)。collector は立てない (telemetry.md §11)。
#
#   0. juiz_core だけ (feature otel なし) の単体テストのうち telemetry:: (何もしない版の型の大きさ・conf の読み方、issue #717)
#   1. juiz_core (feature otel) の単体テストのうち telemetry:: (in-memory の exporter で Process・Connection・Topic の span、
#      EC の周期の span とメトリクス (issue #715)、ログの trace_id・span_id (issue #716) を確かめる)
#   2. juiz_core (feature otel) の統合テストのうち brokers::http_telemetry (2 つの System を HTTP でつなぐ、issue #713)
#      と brokers::ipc_telemetry (IPC の JZF1 フレームの trace と local ブローカー、issue #714)
#   2b. juiz_core (feature otel) の統合テストのうち plugins::python::telemetry (Python の Process の中で
#      opentelemetry-python が作る span が juiz の Process の span の子になること、issue #718)。
#      python3 に opentelemetry-api・opentelemetry-sdk が要る (CI は test-linux.yml の otel ジョブで入れる)。
#      無ければ失敗にする (JUIZ_TEST_OTEL_PYTHON=1)
#   3. C ABI のブローカー (tcp_test_broker、feature otel) でフレームの trace が届くこと (juiz_broker_suite::telemetry、issue #714)
#   4. feature otel-http を足しても juiz_core・juiz_app がビルドできること
#
# 使い方:
#   scripts/test-otel.sh             # すべて
#   scripts/test-otel.sh --verbose   # cargo に渡す引数
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

step() {
    printf '\n==> %s\n' "$*"
}

step "juiz_core (feature otel なし) の telemetry:: のテスト"
cargo test "$@" -p juiz_core --lib -- telemetry::

step "juiz_core (feature otel) の telemetry:: のテスト"
cargo test "$@" -p juiz_core --features otel --lib -- telemetry::

step "juiz_core (feature otel) の HTTP・IPC・local の伝播の統合テスト"
cargo test "$@" -p juiz_core --features otel --test integration -- brokers::http_telemetry brokers::ipc_telemetry

step "juiz_core (feature otel) の Python の Process の中の span の統合テスト"
JUIZ_TEST_OTEL_PYTHON=1 cargo test "$@" -p juiz_core --features otel --test integration -- plugins::python::telemetry

step "C ABI のブローカー (tcp_test_broker、feature otel) のフレームの trace のテスト"
cargo test "$@" -p juiz_tcp_test_broker --features otel --test broker -- api::trace_

step "feature otel-http で juiz_core・juiz_app をビルドする"
cargo check "$@" -p juiz_core --features otel-http
cargo check "$@" -p juiz_app --features otel-http
