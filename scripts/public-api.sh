#!/usr/bin/env bash
# juiz の Rust クレートの公開 API の一覧(docs/public-api/<クレート>.txt)を作る・確かめるスクリプト(issue #743)。
#
# cargo-public-api(rustdoc の JSON を使う。nightly が要る)で、juiz_core・juiz_sdk・juiz_macro・juiz_types の
# 公開 API を 1 行 1 項目で書き出す。既定の feature で作る。blanket impl と auto trait の impl は省く(-ss)。
# 公開 API を変える PR では、このスクリプトで一覧を作り直して差分を PR に含める。CI(public-api.yml)は --check で確かめる。
#
# 使い方:
#   scripts/public-api.sh            # 一覧を作り直す
#   scripts/public-api.sh --check    # 一覧と今のソースが合っているかを確かめる(違えば差分を出して 1 で終わる)
#
# 必要なもの(版は出力の形が変わらないよう固定する。上げるときは一覧も作り直す):
#   rustup toolchain install nightly-2026-12-06 --profile minimal
#   cargo install cargo-public-api --version 0.53.0 --locked
#
# 環境変数:
#   JUIZ_PUBLIC_API_TOOLCHAIN  使う nightly(既定: nightly-2026-12-06)
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

toolchain="${JUIZ_PUBLIC_API_TOOLCHAIN:-nightly-2026-12-06}"
crates=(juiz_types juiz_macro juiz_sdk juiz_core)
out_dir="docs/public-api"

check=0
case "${1:-}" in
    --check) check=1 ;;
    "") ;;
    -h | --help)
        sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    *)
        echo "unknown argument: $1" >&2
        exit 2
        ;;
esac

if ! cargo public-api --version >/dev/null 2>&1; then
    echo "cargo-public-api が見つかりません。cargo install cargo-public-api --version 0.53.0 --locked で入れてください" >&2
    exit 1
fi
if ! rustup run "$toolchain" rustc --version >/dev/null 2>&1; then
    echo "$toolchain が見つかりません。rustup toolchain install $toolchain --profile minimal で入れてください" >&2
    exit 1
fi

# pyo3 のビルドスクリプトが使う Python(scripts/test.sh と同じ)
export PYO3_PYTHON="${PYO3_PYTHON:-python3}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

status=0
for crate in "${crates[@]}"; do
    echo "==> $crate" >&2
    cargo "+$toolchain" public-api -p "$crate" -ss --color never >"$tmp/$crate.txt"
    if [[ $check -eq 1 ]]; then
        if ! diff -u "$out_dir/$crate.txt" "$tmp/$crate.txt"; then
            echo "::error file=$out_dir/$crate.txt::$crate の公開 API が $out_dir/$crate.txt と違います。scripts/public-api.sh で作り直し、差分を PR に含めてください" >&2
            status=1
        fi
    else
        mkdir -p "$out_dir"
        cp "$tmp/$crate.txt" "$out_dir/$crate.txt"
    fi
done
exit $status
