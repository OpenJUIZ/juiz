//! IPC ブローカーを立てた System に、pyjuiz の IPC クライアント (juiz.proxy.IpcProxy) で繋ぐテスト (issue #236)
//!
//! HTTP ブローカーは止めたまま System を起動し、別プロセスの Python で
//! bindings/pyjuiz/test/system/ipc_proxy_test.py を実行する。Process / Container の呼び出しに加えて、
//! 画像 (形式ごと) と数の配列の引数と戻り値、エラー応答を確かめる。
//! Process と conf は brokers::ipc_api のものを使う。比べるため、同じ Process を HTTP でも呼ぶ。

use juiz_core::prelude::*;
use juiz_core::testing::SystemTestExt;

use crate::brokers::ipc_api::{server_manifest, setup_test_processes};


#[test]
fn pyjuiz_proxy_over_ipc_broker() -> JuizResult<()> {
    crate::common::logger::init();
    let ipc_name = "pyjuiz_ipc_test";
    let mut manifest = server_manifest("pyjuiz_ipc_proxy_test", ipc_name);
    manifest["option"]["http_broker"] = jvalue!({ "start": true, "port": 0 });
    // c0 に 3D モデルを持たせる (issue #382)
    let model = crate::pyjuiz::proxy::write_model_file("pyjuiz_ipc_proxy_test");
    manifest["containers"][0]["model"] = jvalue!({ "path": model.to_string_lossy() });
    System::new(manifest)?
        .setup()?
        .run_and_do_once(|system| {
            setup_test_processes(system)?;
            let port = system.http_port()?;
            let python = std::env::var("PYO3_PYTHON").unwrap_or_else(|_| "python3".to_owned());
            let output = std::process::Command::new(python)
                .current_dir("../bindings/pyjuiz")
                .env("PYTHONPATH", ".")
                .args(["test/system/ipc_proxy_test.py", ipc_name, port.to_string().as_str()])
                .arg(&model)
                .output()?;
            assert!(
                output.status.success(),
                "ipc_proxy_test.py failed\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{}", String::from_utf8_lossy(&output.stdout));
            Ok(())
        })
}
