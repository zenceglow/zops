//! 跑外部命令，并把输出**实时**喂给调用方。
//!
//! 安装类操作的唯一要求是「看得见」：dnf / apt / curl 会跑几十秒到几分钟，
//! 以前用 `output()` 把 stdout 全憋在管道里，用户面前只有一个转圈 —— 装到哪一步、
//! 卡在哪个源、报了什么错，一概不知道。这里把 stdout/stderr 各自开一个读线程，
//! 逐行交给调用方的 sink，同时留一份尾巴用于失败时的错误信息。

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 日志出口。安装链路里每一层都拿着它，谁都能往任务日志里写一行。
pub type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// 什么都不做的 sink：给不需要进度的旧调用方用。
pub fn silent() -> Sink {
    Arc::new(|_: &str| {})
}

/// 跑一条命令，不要进度。返回 stdout（已 trim）。
pub fn run(what: &str, cmd: &mut Command, timeout: Duration) -> Result<String, String> {
    run_with(what, cmd, &silent(), timeout)
}

/// 跑一条命令，输出逐行进 sink。返回 stdout（已 trim）。
pub fn run_with(
    what: &str,
    cmd: &mut Command,
    sink: &Sink,
    timeout: Duration,
) -> Result<String, String> {
    sink(&format!("▶ {what}"));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{what} 失败：无法执行命令（{e}）"))?;

    let stdout_buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let stderr_buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(read_lines(out, sink.clone(), stdout_buf.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(read_lines(err, sink.clone(), stderr_buf.clone()));
    }

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(150)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                for r in readers {
                    let _ = r.join();
                }
                return Err(format!(
                    "{what} 超时（{}s 没跑完，已终止）—— 多半是网络不通或源太慢",
                    timeout.as_secs()
                ));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("{what} 失败：等待命令退出出错（{e}）"));
            }
        }
    };
    for r in readers {
        let _ = r.join();
    }

    if status.success() {
        let out = join(&stdout_buf);
        Ok(out.trim().to_string())
    } else {
        let err = join(&stderr_buf);
        let err: String = err.trim().chars().take(400).collect();
        Err(if err.is_empty() {
            format!("{what} 失败（退出码 {:?}）", status.code())
        } else {
            format!("{what} 失败：{err}")
        })
    }
}

fn read_lines<R: Read + Send + 'static>(
    src: R,
    sink: Sink,
    buf: Arc<Mutex<Vec<String>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(src).lines() {
            let Ok(line) = line else { break };
            let line = line.trim_end().to_string();
            if line.is_empty() {
                continue;
            }
            sink(&line);
            let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
            // 只留最后 200 行：错误信息要的是尾巴，不是整篇构建日志。
            if b.len() >= 200 {
                b.remove(0);
            }
            b.push(line);
        }
    })
}

fn join(buf: &Arc<Mutex<Vec<String>>>) -> String {
    buf.lock()
        .unwrap_or_else(|e| e.into_inner())
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 输出会逐行进_sink() {
        let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink: Sink = {
            let lines = lines.clone();
            Arc::new(move |l: &str| lines.lock().unwrap().push(l.to_string()))
        };
        let out = run_with(
            "echo",
            Command::new("sh").args(["-c", "echo hello; echo boom >&2"]),
            &sink,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(out, "hello");
        let got = lines.lock().unwrap().clone();
        assert!(got.iter().any(|l| l.contains("hello")), "{got:?}");
        assert!(got.iter().any(|l| l.contains("boom")), "{got:?}");
    }

    #[test]
    fn 非零退出带上_stderr() {
        let err = run_with(
            "false",
            Command::new("sh").args(["-c", "echo 源不可达 >&2; exit 3"]),
            &silent(),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(err.contains("源不可达"), "{err}");
    }

    #[test]
    fn 超时会杀掉子进程() {
        let started = Instant::now();
        let err = run_with(
            "slow",
            Command::new("sh").args(["-c", "sleep 30"]),
            &silent(),
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(err.contains("超时"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
