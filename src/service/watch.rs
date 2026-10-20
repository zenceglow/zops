//! 盯两件会让人半夜爬起来的事：机器压力越线、容器掉线。
//!
//! 通知渠道配好了没人发，等于没配。这个任务就是那个"没人发"里最有价值的两条：
//! 磁盘写满、容器挂了 —— 都是不该等到用户第二天打开面板才知道的事。
//!
//! 压力告警只报数字不够：「CPU 97%」回答不了「那我现在该干什么」。所以消息
//! 按**现象 → 原因 → 建议**三段给：现象是指标快照，原因是进程/容器榜（按瓶颈
//! 类型选排序），建议是对应瓶颈的一句话处置方向。归因数据取不到就发降级版
//! （只带现象）—— 归因失败不该压住告警本身。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::domain::system::SystemOverview;
use crate::service::{
    container::ContainerService, notify::NotifyService, system::SystemService,
};

/// 压力越线阈值。和界面上"告急"那一档对齐（≥90%）。
const PRESSURE_AT: f32 = 90.0;
/// 同一条告警的冷却时间。压力是持续状态，不冷却会一分钟一条刷爆群。
const COOLDOWN: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_secs(60);
/// 归因榜长度。3 个够定位凶手，又不至于把群消息刷成 top 输出。
const TOP_N: usize = 3;

/// 归因榜的一行：(名字, CPU %, 内存字节)。进程榜与容器榜共用一种形状，
/// 格式化只需要一个函数。
type Load = (String, f32, u64);

pub struct Watcher {
    notify: Arc<NotifyService>,
    system: Arc<SystemService>,
    containers: Arc<ContainerService>,
}

impl Watcher {
    pub fn new(
        notify: Arc<NotifyService>,
        system: Arc<SystemService>,
        containers: Arc<ContainerService>,
    ) -> Self {
        Self {
            notify,
            system,
            containers,
        }
    }

    pub async fn run(self) {
        let mut last_alert: Option<Instant> = None;
        // None = 还没取到第一份快照。第一次不能报"全挂了"，那只是我们刚开始看。
        let mut running: Option<HashSet<String>> = None;

        loop {
            tokio::time::sleep(POLL).await;

            let overview = self.system.overview();
            // 容器列表一趟取两用（压力归因 + 掉线检测），省一轮 Docker 往返；
            // list 里每个容器要 inspect + stats，能少问一次是一次。
            let containers = self.containers.list().await.ok();

            let (worst, which) = worst_pressure(&overview);
            if worst >= PRESSURE_AT {
                let due = last_alert
                    .map(|t| t.elapsed() >= COOLDOWN)
                    .unwrap_or(true);
                if due {
                    let (by_memory, show_rank) = rank_mode(which);
                    // 归因就地取：top_processes 不自己 refresh，复用 overview() 刚
                    // 刷过的那一轮（进程 CPU 是两次刷新的差值）。
                    let procs: Vec<Load> = self
                        .system
                        .top_processes(by_memory, TOP_N)
                        .into_iter()
                        .map(|p| (p.name, p.cpu_percent, p.mem_bytes))
                        .collect();
                    let conts: Vec<Load> = containers
                        .as_ref()
                        .map(|l| {
                            l.containers
                                .iter()
                                .filter(|c| c.state == "running")
                                .map(|c| {
                                    (
                                        c.name.clone(),
                                        c.cpu_percent.unwrap_or(0.0) as f32,
                                        c.mem_used.unwrap_or(0),
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    let title = format!(
                        "{} 压力告警：{} {:.0}%",
                        crate::service::notify::hostname(),
                        which,
                        worst
                    );
                    let text = pressure_text(&overview, which, &procs, &conts, show_rank);
                    let (sent, ok) = self.notify.broadcast("pressure", &title, &text).await;
                    // 只有真发出去才开始冷却：渠道配错了就一声不吭，比重复提醒更糟。
                    if sent > 0 && ok > 0 {
                        last_alert = Some(Instant::now());
                    }
                }
            } else {
                // 回落了就把冷却清掉，下次越线立刻提醒，不用等满半小时。
                last_alert = None;
            }

            if let Some(list) = containers {
                let now: HashSet<String> = list
                    .containers
                    .iter()
                    .filter(|c| c.state == "running")
                    .map(|c| c.name.clone())
                    .collect();
                if let Some(prev) = running.as_ref() {
                    let mut gone: Vec<&String> = prev.difference(&now).collect();
                    gone.sort();
                    for name in gone {
                        let title = format!("容器掉线：{name}");
                        let text = format!(
                            "{} 上的 {name} 不在运行了。先看它的日志再决定要不要重启。",
                            crate::service::notify::hostname()
                        );
                        self.notify.broadcast("container", &title, &text).await;
                    }
                }
                running = Some(now);
            }
        }
    }
}

/// 按瓶颈类型定归因榜的排序键，以及要不要给榜。
/// 内存/Swap 瓶颈看内存榜，CPU/负载看 CPU 榜；磁盘写满和进程占用没有必然
/// 关系（多半是日志/镜像/上传堆积），给榜只会误导，只在建议里指方向。
fn rank_mode(which: &str) -> (bool, bool) {
    match which {
        "内存" | "Swap" => (true, true),
        "磁盘" => (false, false),
        _ => (false, true),
    }
}

fn swap_percent(o: &SystemOverview) -> f32 {
    if o.swap_total == 0 {
        0.0
    } else {
        (o.swap_used as f32 / o.swap_total as f32) * 100.0
    }
}

/// 最紧张的那个盘：(百分比, 挂载点, 剩余字节)。磁盘满时只报总百分比没用，
/// 得说清是哪个挂载点、还剩多少。
fn worst_disk(o: &SystemOverview) -> (f32, String, u64) {
    o.disks
        .iter()
        .filter(|d| d.total >= 1 << 30)
        .map(|d| {
            (
                d.percent,
                d.mount.clone(),
                d.total.saturating_sub(d.used),
            )
        })
        .fold(
            (0.0, String::new(), 0u64),
            |acc, cur| if cur.0 > acc.0 { cur } else { acc },
        )
}

/// 压力和界面上一样取最紧张的那一项，并回传是哪一项。
fn worst_pressure(o: &SystemOverview) -> (f32, &'static str) {
    let load = if o.cpu_cores > 0 {
        (o.load_avg.first().copied().unwrap_or(0.0) as f32 / o.cpu_cores as f32) * 100.0
    } else {
        0.0
    };
    [
        (o.cpu_usage, "CPU"),
        (o.memory_percent, "内存"),
        (worst_disk(o).0, "磁盘"),
        (swap_percent(o), "Swap"),
        (load, "负载"),
    ]
    .into_iter()
    .fold((0.0, "CPU"), |acc, cur| if cur.0 > acc.0 { cur } else { acc })
}

fn human_bytes(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.1}GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{}MB", b / (1 << 20))
    }
}

/// 归因榜一行：`java 210%、node 80%`（或内存口径 `java 1.2GB、…`）。
/// 进程榜在上层已经排好序，容器榜没有——这里统一排一次，两边只差排序键。
fn rank_line(items: &[Load], by_memory: bool) -> String {
    let mut v = items.to_vec();
    if by_memory {
        v.sort_by(|a, b| b.2.cmp(&a.2));
    } else {
        v.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    let parts: Vec<String> = v
        .iter()
        .take(TOP_N)
        .map(|(name, cpu, mem)| {
            if by_memory {
                format!("{name} {}", human_bytes(*mem))
            } else {
                format!("{name} {cpu:.0}%")
            }
        })
        .collect();
    if parts.is_empty() {
        "（无数据）".into()
    } else {
        parts.join("、")
    }
}

fn suggestion(which: &str) -> &'static str {
    match which {
        "内存" => "看内存榜的大户该不该吃这么多（疑似泄漏就重启它）；不够就加内存或停掉用不上的服务。",
        "磁盘" => "先清日志（/var/log）和 docker 垃圾（面板「垃圾清理」），再用 du -sh * 看哪个目录在涨。",
        "Swap" => "物理内存不够在换页，按内存处理：看内存榜；确认有没有本该停掉的服务还在跑。",
        "负载" => "负载高多半是任务在等 CPU/IO：结合 CPU 榜看 iowait（top / iotop），排队堆积就减少并发任务。",
        _ => "看 CPU 榜定位大户：确认是否在跑构建/批处理；不是的话 top -H -p <pid> 看线程，或重启/限流它。",
    }
}

/// 现象 → 原因 → 建议。show_rank=false（磁盘）时跳过归因榜段。
fn pressure_text(
    o: &SystemOverview,
    which: &str,
    procs: &[Load],
    conts: &[Load],
    show_rank: bool,
) -> String {
    let load = o.load_avg.first().copied().unwrap_or(0.0);
    let (disk_pct, disk_mount, disk_free) = worst_disk(o);
    let mut text = format!(
        "现象：瓶颈在{}（{:.0}%）。CPU {:.0}%，内存 {:.0}%（{}/{}），磁盘 {:.0}%（{} 剩 {}），Swap {:.0}%，负载 {:.1}/{} 核。",
        which,
        worst_pressure(o).0,
        o.cpu_usage,
        o.memory_percent,
        human_bytes(o.memory_used),
        human_bytes(o.memory_total),
        disk_pct,
        if disk_mount.is_empty() { "—" } else { &disk_mount },
        human_bytes(disk_free),
        swap_percent(o),
        load,
        o.cpu_cores,
    );
    if show_rank {
        let by_memory = matches!(which, "内存" | "Swap");
        text.push_str(&format!(
            "\n\n原因·{}榜：\n进程：{}\n容器：{}",
            if by_memory { "内存" } else { "CPU" },
            rank_line(procs, by_memory),
            rank_line(conts, by_memory),
        ));
    }
    text.push_str(&format!("\n\n建议：{}", suggestion(which)));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::system::{DiskInfo, SystemOverview};

    fn overview() -> SystemOverview {
        SystemOverview {
            hostname: "h".into(),
            os: String::new(),
            kernel: String::new(),
            uptime_secs: 0,
            cpu_usage: 10.0,
            cpu_cores: 8,
            memory_total: 16 << 30,
            memory_used: 8 << 30,
            memory_percent: 50.0,
            swap_total: 4 << 30,
            swap_used: 1 << 30,
            disks: vec![DiskInfo {
                mount: "/".into(),
                total: 100 << 30,
                used: 40 << 30,
                percent: 40.0,
            }],
            network: vec![],
            load_avg: vec![4.0],
            processes: 1,
        }
    }

    #[test]
    fn 压力取最紧张的一项() {
        let mut o = overview();
        assert_eq!(worst_pressure(&o).1, "内存"); // 50% 最高
        o.cpu_usage = 97.0;
        assert_eq!(worst_pressure(&o), (97.0, "CPU"));
        // 负载按核数折算：4 核上 load=4 就是刚好跑满。
        o.cpu_usage = 10.0;
        o.cpu_cores = 4;
        o.load_avg = vec![4.0];
        assert_eq!(worst_pressure(&o), (100.0, "负载"));
    }

    #[test]
    fn 小分区不算进磁盘压力() {
        let mut o = overview();
        o.memory_percent = 1.0;
        o.disks = vec![DiskInfo {
            mount: "/var/lib/docker".into(),
            total: 100 << 20, // 100MB 的 overlay
            used: 99 << 20,
            percent: 99.0,
        }];
        assert_eq!(worst_pressure(&o).1, "负载"); // 8 核 load 4 = 50%
    }

    #[test]
    fn 磁盘要说清挂载点和剩余空间() {
        let mut o = overview();
        o.disks.push(DiskInfo {
            mount: "/data".into(),
            total: 200 << 30,
            used: 190 << 30,
            percent: 95.0,
        });
        let (pct, mount, free) = worst_disk(&o);
        assert_eq!(pct, 95.0);
        assert_eq!(mount, "/data");
        assert_eq!(free, 10 << 30);
    }

    #[test]
    fn 归因榜按瓶颈类型排序() {
        let items: Vec<Load> = vec![
            ("java".into(), 210.0, 1 << 30),
            ("node".into(), 80.0, 4 << 30),
            ("redis".into(), 5.0, 2 << 30),
        ];
        // CPU 口径：java 打头
        assert_eq!(rank_line(&items, false), "java 210%、node 80%、redis 5%");
        // 内存口径：node 打头
        assert_eq!(
            rank_line(&items, true),
            "node 4.0GB、redis 2.0GB、java 1.0GB"
        );
    }

    #[test]
    fn 归因榜最多三条且空榜不崩() {
        let items: Vec<Load> = (0..5)
            .map(|i| (format!("p{i}"), i as f32, (i as u64) << 20))
            .collect();
        assert_eq!(rank_line(&items, false).matches('、').count(), 2);
        assert_eq!(rank_line(&[], false), "（无数据）");
    }

    #[test]
    fn 告警是现象原因建议三段() {
        let o = overview();
        let procs: Vec<Load> = vec![("java".into(), 210.0, 1 << 30)];
        let conts: Vec<Load> = vec![("zenceglow-server".into(), 150.0, 2 << 30)];
        let text = pressure_text(&o, "CPU", &procs, &conts, true);
        assert!(text.contains("现象：瓶颈在CPU"));
        assert!(text.contains("原因·CPU榜"));
        assert!(text.contains("进程：java 210%"));
        assert!(text.contains("容器：zenceglow-server 150%"));
        assert!(text.contains("建议："));
    }

    #[test]
    fn 磁盘瓶颈不给归因榜() {
        let o = overview();
        let text = pressure_text(&o, "磁盘", &[], &[], false);
        assert!(text.contains("现象："));
        assert!(!text.contains("原因·"));
        assert!(text.contains("建议："));
    }

    #[test]
    fn 归因缺数据时降级不缺段落() {
        let o = overview();
        // 无榜数据也要能发出现象 + 建议（空榜渲染成"无数据"，不是整段消失）
        let text = pressure_text(&o, "内存", &[], &[], true);
        assert!(text.contains("现象："));
        assert!(text.contains("（无数据）"));
        assert!(text.contains("建议："));
    }
}
