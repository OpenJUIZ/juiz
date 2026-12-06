//! `system/add_mastersystem` の要求で、相手 (マスター) のブローカー名の住所を、要求の送り元の住所に置き換える。
//!
//! マスターは自分のブローカー名を `localhost:8000` のように送ってくることがあるので、
//! サブシステム側からは要求の送り元 (`remote_addr`) の IP とブローカー名のポートを組み合わせて繋ぎ直す。
//! 以前は HTTP ルーターと CRUDBroker に同じ処理が書かれていて、値が欠けていると panic していた (issue #745)。

use std::net::{IpAddr, SocketAddr};

use crate::prelude::*;
use juiz_sdk::anyhow::anyhow;

fn invalid(message: String) -> juiz_sdk::anyhow::Error {
    anyhow!(JuizError::InvalidArgumentError { message })
}

/// `host:port` (IPv6 は `[addr]:port`) のポートの部分。最後の `:` の後ろを使う。
fn port_of(broker_name: &str) -> Option<&str> {
    let (_, port) = broker_name.rsplit_once(':')?;
    if port.is_empty() || port.contains(']') {
        None
    } else {
        Some(port)
    }
}

/// ブローカー名に入れる住所。IPv6 は `[...]` で囲む。IPv4 を写した IPv6 (`::ffff:a.b.c.d`) は IPv4 に戻す。
fn host_of(remote_addr: &SocketAddr) -> String {
    match remote_addr.ip().to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    }
}

/// profile (`{"subsystem": {"broker_name": "host:port", ...}}`) の broker_name を `<remote の IP>:<port>` にする。
pub(crate) fn rewrite_master_broker_name(
    profile: &mut Value,
    remote_addr: &SocketAddr,
) -> JuizResult<()> {
    let subsystem = profile
        .as_object_mut()
        .and_then(|o| o.get_mut("subsystem"))
        .and_then(|s| s.as_object_mut())
        .ok_or_else(|| {
            invalid("system/add_mastersystem requires profile.subsystem object".to_owned())
        })?;
    let broker_name = subsystem
        .get("broker_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            invalid("system/add_mastersystem requires profile.subsystem.broker_name string".to_owned())
        })?;
    let port = port_of(broker_name).ok_or_else(|| {
        invalid(format!(
            "system/add_mastersystem: profile.subsystem.broker_name ({broker_name}) has no port"
        ))
    })?;
    let new_broker_name = format!("{}:{}", host_of(remote_addr), port);
    subsystem.insert("broker_name".to_owned(), jvalue!(new_broker_name));
    Ok(())
}

/// CapsuleMap の `profile` 引数に [`rewrite_master_broker_name`] をかける。
pub(crate) fn rewrite_master_broker_name_in(
    capsule_map: &CapsuleMap,
    remote_addr: &SocketAddr,
) -> JuizResult<()> {
    let profile = capsule_map.get("profile").map_err(|_| {
        invalid("system/add_mastersystem requires argument 'profile'".to_owned())
    })?;
    profile.lock_modify_as_value(|v| rewrite_master_broker_name(v, remote_addr))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(broker_name: Value) -> Value {
        jvalue!({"subsystem": {"uuid": "x", "broker_name": broker_name}})
    }

    fn name(v: &Value) -> &str {
        v["subsystem"]["broker_name"].as_str().unwrap()
    }

    #[test]
    fn replaces_host_with_ipv4_remote() {
        let mut p = profile(jvalue!("localhost:8000"));
        rewrite_master_broker_name(&mut p, &"192.168.1.5:54321".parse().unwrap()).unwrap();
        assert_eq!(name(&p), "192.168.1.5:8000");
    }

    #[test]
    fn ipv6_remote_is_bracketed() {
        let mut p = profile(jvalue!("localhost:8000"));
        rewrite_master_broker_name(&mut p, &"[fe80::1]:54321".parse().unwrap()).unwrap();
        assert_eq!(name(&p), "[fe80::1]:8000");
    }

    #[test]
    fn ipv4_mapped_ipv6_remote_becomes_ipv4() {
        let mut p = profile(jvalue!("localhost:8000"));
        rewrite_master_broker_name(&mut p, &"[::ffff:10.0.0.2]:54321".parse().unwrap()).unwrap();
        assert_eq!(name(&p), "10.0.0.2:8000");
    }

    #[test]
    fn ipv6_broker_name_keeps_its_port() {
        let mut p = profile(jvalue!("[::1]:8000"));
        rewrite_master_broker_name(&mut p, &"127.0.0.1:1".parse().unwrap()).unwrap();
        assert_eq!(name(&p), "127.0.0.1:8000");
    }

    #[test]
    fn broken_profiles_are_errors() {
        let remote: SocketAddr = "127.0.0.1:1".parse().unwrap();
        for mut p in [
            jvalue!(1),
            jvalue!({}),
            jvalue!({"subsystem": 1}),
            jvalue!({"subsystem": {}}),
            profile(jvalue!(8000)),
            profile(jvalue!("localhost")),
            profile(jvalue!("localhost:")),
            profile(jvalue!("[::1]")),
        ] {
            assert!(rewrite_master_broker_name(&mut p, &remote).is_err(), "{p}");
        }
    }

    #[test]
    fn missing_profile_argument_is_error() {
        let cm = CapsuleMap::new();
        assert!(rewrite_master_broker_name_in(&cm, &"127.0.0.1:1".parse().unwrap()).is_err());
    }
}
