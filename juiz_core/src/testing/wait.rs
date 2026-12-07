//! sleep の代わりに「条件が成り立つまで待つ」関数 (#750)。
//!
//! どれも上限 (`timeout`) を過ぎたら panic する (テストの失敗にする)。ただし [`try_wait_until`] は
//! panic せずに偽を返す (Drop の中など、panic させたくないところで使う)。
//! 確かめる間隔は 5ms から始めて、200ms まで倍にしていく。すぐ成り立つ条件はすぐ返り、
//! 遅い条件 (別プロセスの起動など) を何度も叩きすぎない。

use std::fmt::Debug;
use std::time::{Duration, Instant};

/// 待つ上限の目安。CI の遅い機械 (Windows・カバレッジ) でも足りる長さ
pub const TIMEOUT: Duration = Duration::from_secs(30);

const FIRST_INTERVAL: Duration = Duration::from_millis(5);
const MAX_INTERVAL: Duration = Duration::from_millis(200);
/// [`assert_stays`] の間隔。一瞬だけ崩れる状態も捕まえられるよう短くする
const STAY_INTERVAL: Duration = Duration::from_micros(200);

/// 間隔を伸ばしながら `f` を呼び、`Some` を返したらその値を返す。`timeout` を過ぎたら `None`
fn poll<T>(timeout: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    let mut interval = FIRST_INTERVAL;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        std::thread::sleep(interval.min(deadline - now));
        interval = (interval * 2).min(MAX_INTERVAL);
    }
}

/// `f` が真を返すまで待つ。`timeout` を過ぎたら `what` を添えて panic する
#[track_caller]
pub fn wait_until(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    if poll(timeout, || f().then_some(())).is_none() {
        panic!("timed out ({timeout:?}) waiting for: {what}");
    }
}

/// `f` が真を返すまで待ち、成り立てば真、`timeout` を過ぎたら偽を返す (panic しない)
pub fn try_wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    poll(timeout, || f().then_some(())).is_some()
}

/// `f` が `Some` を返すまで待ち、その値を返す。`timeout` を過ぎたら panic する
#[track_caller]
pub fn wait_for<T>(what: &str, timeout: Duration, f: impl FnMut() -> Option<T>) -> T {
    match poll(timeout, f) {
        Some(v) => v,
        None => panic!("timed out ({timeout:?}) waiting for: {what}"),
    }
}

/// `f` が `Ok` を返すまで待ち、その値を返す。`timeout` を過ぎたら最後のエラーを添えて panic する。
/// 起動を待つ間の接続の失敗のように、途中のエラーは気にしないときに使う
#[track_caller]
pub fn wait_ok<T, E: Debug>(
    what: &str,
    timeout: Duration,
    mut f: impl FnMut() -> Result<T, E>,
) -> T {
    let mut last = None;
    let r = poll(timeout, || match f() {
        Ok(v) => Some(v),
        Err(e) => {
            last = Some(e);
            None
        }
    });
    match r {
        Some(v) => v,
        None => panic!("timed out ({timeout:?}) waiting for: {what}. last error: {last:?}"),
    }
}

/// `duration` の間ずっと `f` が真のままであることを確かめる (「何も起きない」ことの確認)。
/// 一度でも偽になったら panic する。確かめる間隔は 200µs
#[track_caller]
pub fn assert_stays(what: &str, duration: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + duration;
    let mut checks = 0u32;
    loop {
        checks += 1;
        if !f() {
            panic!("'{what}' did not hold (after {checks} checks)");
        }
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        std::thread::sleep(STAY_INTERVAL.min(deadline - now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn wait_until_returns_when_condition_holds() {
        let n = Cell::new(0);
        let start = Instant::now();
        wait_until("3 calls", TIMEOUT, || {
            n.set(n.get() + 1);
            n.get() >= 3
        });
        assert_eq!(n.get(), 3);
        // 5ms + 10ms ほどで返る
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    #[should_panic(expected = "timed out")]
    fn wait_until_panics_after_timeout() {
        wait_until("never", Duration::from_millis(30), || false);
    }

    #[test]
    fn try_wait_until_returns_false_after_timeout() {
        assert!(!try_wait_until(Duration::from_millis(20), || false));
        assert!(try_wait_until(Duration::from_millis(20), || true));
    }

    #[test]
    fn wait_for_returns_value() {
        let n = Cell::new(0);
        let v = wait_for("value", TIMEOUT, || {
            n.set(n.get() + 1);
            (n.get() == 2).then_some("ok")
        });
        assert_eq!(v, "ok");
    }

    #[test]
    #[should_panic(expected = "last error: Some(\"not yet\")")]
    fn wait_ok_reports_last_error() {
        let _: () = wait_ok("ok", Duration::from_millis(20), || Err("not yet"));
    }

    #[test]
    fn assert_stays_checks_for_duration() {
        let n = Cell::new(0);
        let start = Instant::now();
        assert_stays("true", Duration::from_millis(30), || {
            n.set(n.get() + 1);
            true
        });
        assert!(start.elapsed() >= Duration::from_millis(30));
        assert!(n.get() > 1);
    }

    #[test]
    #[should_panic(expected = "did not hold")]
    fn assert_stays_panics_when_condition_breaks() {
        let n = Cell::new(0);
        assert_stays("less than 3", Duration::from_secs(5), || {
            n.set(n.get() + 1);
            n.get() < 3
        });
    }
}
