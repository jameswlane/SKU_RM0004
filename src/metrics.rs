//! Reads system state from /proc and /sys, without spawning any processes.

use std::{
    fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use nix::{ifaddrs::getifaddrs, sys::statvfs::statvfs};

/// One reading. Anything that could not be read is `None` rather than a made-up zero.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub hostname: String,
    pub cpu_percent: Option<f32>,
    pub load: Option<[f32; 3]>,
    pub memory_percent: Option<f32>,
    /// Celsius.
    pub temperature: Option<f32>,
    pub under_voltage: bool,
    pub uptime: Option<Duration>,
    /// Running Docker containers, if Docker is running.
    pub containers: Option<usize>,
    pub network: Option<Network>,
    pub disks: Vec<Disk>,
}

/// The interface that carries the default route.
#[derive(Debug, Clone, PartialEq)]
pub struct Network {
    pub interface: String,
    pub address: Option<Ipv4Addr>,
    pub link_mbps: Option<u32>,
    pub receive_rate: Option<f64>,
    pub transmit_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub mount: PathBuf,
    pub used: u64,
    pub total: u64,
    /// As `df` reports it: excludes blocks reserved for root.
    pub percent: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CpuTimes {
    busy: u64,
    total: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct Traffic {
    interface: String,
    received: u64,
    transmitted: u64,
    at: Instant,
}

/// CPU use and network rates are differences, so the sampler keeps the last counters.
pub struct Sampler {
    root: PathBuf,
    disks: Vec<PathBuf>,
    cpu: Option<CpuTimes>,
    traffic: Option<Traffic>,
}

impl Sampler {
    /// `root` is `/` outside of tests.
    pub fn new(root: impl Into<PathBuf>, disks: Vec<PathBuf>) -> Self {
        Self {
            root: root.into(),
            disks,
            cpu: None,
            traffic: None,
        }
    }

    pub fn sample(&mut self, now: Instant) -> Snapshot {
        let cpu = self.read("proc/stat").and_then(|text| cpu_times(&text));
        let cpu_percent = match (self.cpu, cpu) {
            (Some(before), Some(after)) => cpu_percent(before, after),
            _ => None,
        };
        self.cpu = cpu;

        Snapshot {
            hostname: nix::unistd::gethostname()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            cpu_percent,
            load: self.read("proc/loadavg").and_then(|text| load(&text)),
            memory_percent: self
                .read("proc/meminfo")
                .and_then(|text| memory_percent(&text)),
            temperature: self
                .read_number::<f32>("sys/class/thermal/thermal_zone0/temp")
                .map(|millidegrees| millidegrees / 1000.0),
            under_voltage: self.under_voltage(),
            uptime: self.read("proc/uptime").and_then(|text| uptime(&text)),
            containers: self.containers(),
            network: self.network(now),
            disks: self.disks.iter().filter_map(|m| disk(m)).collect(),
        }
    }

    fn network(&mut self, now: Instant) -> Option<Network> {
        let interface = default_interface(&self.read("proc/net/route")?)?;
        let statistics = format!("sys/class/net/{interface}/statistics");
        let traffic = (|| {
            Some(Traffic {
                interface: interface.clone(),
                received: self.read_number(&format!("{statistics}/rx_bytes"))?,
                transmitted: self.read_number(&format!("{statistics}/tx_bytes"))?,
                at: now,
            })
        })();
        let rates = match (&self.traffic, &traffic) {
            (Some(before), Some(after)) => traffic_rates(before, after),
            _ => None,
        };
        self.traffic = traffic;

        Some(Network {
            address: ipv4_address(&interface),
            link_mbps: self.read_number(&format!("sys/class/net/{interface}/speed")),
            receive_rate: rates.map(|r| r.0),
            transmit_rate: rates.map(|r| r.1),
            interface,
        })
    }

    /// Counting Docker's cgroups avoids needing access to its root-equivalent socket.
    fn containers(&self) -> Option<usize> {
        let slice = self.root.join("sys/fs/cgroup/system.slice");
        if !slice.join("docker.service").exists() {
            return None;
        }
        let count = fs::read_dir(slice)
            .ok()?
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.starts_with("docker-") && name.ends_with(".scope"))
            .count();
        Some(count)
    }

    fn under_voltage(&self) -> bool {
        let Ok(monitors) = fs::read_dir(self.root.join("sys/class/hwmon")) else {
            return false;
        };
        monitors.flatten().map(|entry| entry.path()).any(|path| {
            let is = |file: &str, value: &str| {
                fs::read_to_string(path.join(file)).is_ok_and(|text| text.trim() == value)
            };
            is("name", "rpi_volt") && is("in0_lcrit_alarm", "1")
        })
    }

    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.root.join(path)).ok()
    }

    fn read_number<T: std::str::FromStr>(&self, path: &str) -> Option<T> {
        self.read(path)?.trim().parse().ok()
    }
}

fn cpu_times(stat: &str) -> Option<CpuTimes> {
    let fields: Vec<u64> = stat
        .lines()
        .find_map(|line| line.strip_prefix("cpu "))?
        .split_whitespace()
        // user nice system idle iowait irq softirq steal; guest time is already in user.
        .take(8)
        .map(|field| field.parse().ok())
        .collect::<Option<_>>()?;
    let total: u64 = fields.iter().sum();
    let idle = fields.get(3)? + fields.get(4)?;
    Some(CpuTimes {
        busy: total - idle,
        total,
    })
}

fn cpu_percent(before: CpuTimes, after: CpuTimes) -> Option<f32> {
    let total = after.total.checked_sub(before.total).filter(|t| *t > 0)?;
    // iowait can go backwards, which makes busy appear to shrink or outgrow the total.
    let busy = after.busy.saturating_sub(before.busy).min(total);
    Some(busy as f32 / total as f32 * 100.0)
}

fn memory_percent(meminfo: &str) -> Option<f32> {
    let field = |name: &str| -> Option<f32> {
        meminfo
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let total = field("MemTotal:").filter(|t| *t > 0.0)?;
    // Not MemFree: the page cache makes that look nearly full on a healthy system.
    Some((total - field("MemAvailable:")?) / total * 100.0)
}

fn load(loadavg: &str) -> Option<[f32; 3]> {
    let mut fields = loadavg.split_whitespace().map(|f| f.parse().ok());
    Some([fields.next()??, fields.next()??, fields.next()??])
}

fn uptime(text: &str) -> Option<Duration> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

fn default_interface(routes: &str) -> Option<String> {
    routes
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let is_default =
                fields.get(1) == Some(&"00000000") && fields.get(7) == Some(&"00000000");
            is_default.then_some((fields.get(6)?.parse::<u32>().ok()?, fields[0]))
        })
        .min_by_key(|(metric, _)| *metric)
        .map(|(_, interface)| interface.to_owned())
}

fn traffic_rates(before: &Traffic, after: &Traffic) -> Option<(f64, f64)> {
    if before.interface != after.interface {
        return None;
    }
    let seconds = after.at.duration_since(before.at).as_secs_f64();
    if seconds <= 0.0 {
        return None;
    }
    // Counters restart from zero when an interface is re-created.
    let received = after.received.checked_sub(before.received)?;
    let transmitted = after.transmitted.checked_sub(before.transmitted)?;
    Some((received as f64 / seconds, transmitted as f64 / seconds))
}

fn ipv4_address(interface: &str) -> Option<Ipv4Addr> {
    getifaddrs()
        .ok()?
        .filter(|entry| entry.interface_name == interface)
        .find_map(|entry| Some(entry.address?.as_sockaddr_in()?.ip()))
}

fn disk(mount: &Path) -> Option<Disk> {
    let stat = statvfs(mount).ok()?;
    let block = stat.fragment_size() as u64;
    let used = stat.blocks() as u64 - stat.blocks_free() as u64;
    let usable = used + stat.blocks_available() as u64;
    (usable > 0).then(|| Disk {
        mount: mount.to_owned(),
        used: used * block,
        total: stat.blocks() as u64 * block,
        percent: used as f32 / usable as f32 * 100.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTES: &str = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0
";

    #[test]
    fn cpu_use_is_the_change_between_readings() {
        let before = cpu_times("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 1 1 1 1").unwrap();
        let after = cpu_times("cpu  130 0 70 840 60 0 0 0 30 0\n").unwrap();
        assert_eq!(cpu_percent(before, after), Some(50.0));
        assert_eq!(cpu_percent(after, after), None);
        assert_eq!(cpu_percent(after, before), None);
    }

    #[test]
    fn memory_ignores_the_page_cache() {
        let text = "MemTotal: 8000000 kB\nMemFree: 100000 kB\nMemAvailable: 6000000 kB\n";
        assert_eq!(memory_percent(text), Some(25.0));
        assert_eq!(memory_percent("MemTotal: 0 kB\nMemAvailable: 0 kB"), None);
    }

    #[test]
    fn default_route_prefers_the_lowest_metric_and_skips_docker() {
        assert_eq!(default_interface(ROUTES).as_deref(), Some("eth0"));
        let docker_only: String = ROUTES
            .lines()
            .filter(|l| !l.contains("0101A8C0"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(default_interface(&docker_only), None);
    }

    #[test]
    fn rates_need_two_readings_of_the_same_interface() {
        let start = Instant::now();
        let before = Traffic {
            interface: "eth0".into(),
            received: 1000,
            transmitted: 500,
            at: start,
        };
        let after = Traffic {
            received: 5000,
            transmitted: 700,
            at: start + Duration::from_secs(2),
            ..before.clone()
        };
        assert_eq!(traffic_rates(&before, &after), Some((2000.0, 100.0)));
        assert_eq!(traffic_rates(&before, &before), None);
        let reset = Traffic {
            received: 0,
            ..after.clone()
        };
        assert_eq!(traffic_rates(&before, &reset), None);
        let other = Traffic {
            interface: "wlan0".into(),
            ..after
        };
        assert_eq!(traffic_rates(&before, &other), None);
    }

    #[test]
    fn samples_a_whole_system_tree() {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("proc/stat", "cpu  100 0 0 900 0 0 0 0 0 0\n");
        write("proc/loadavg", "0.10 0.20 0.30 1/159 319954\n");
        write("proc/uptime", "90061.50 1000.00\n");
        write("proc/net/route", ROUTES);
        write("sys/class/net/eth0/speed", "1000\n");
        write("sys/class/net/eth0/statistics/rx_bytes", "1000\n");
        write("sys/class/net/eth0/statistics/tx_bytes", "1000\n");
        write("sys/class/thermal/thermal_zone0/temp", "52095\n");
        write("sys/class/hwmon/hwmon0/name", "cpu_thermal\n");
        write("sys/class/hwmon/hwmon1/name", "rpi_volt\n");
        write("sys/class/hwmon/hwmon1/in0_lcrit_alarm", "1\n");
        write("sys/fs/cgroup/system.slice/docker.service/x", "");
        write("sys/fs/cgroup/system.slice/docker-abc.scope/x", "");
        write("sys/fs/cgroup/system.slice/docker-def.scope/x", "");

        let mut sampler = Sampler::new(root.path(), vec!["/".into(), "/no/such/mount".into()]);
        let start = Instant::now();
        let first = sampler.sample(start);
        assert_eq!(first.cpu_percent, None);
        assert_eq!(
            first.memory_percent, None,
            "missing file must not read as 0"
        );
        assert_eq!(first.load, Some([0.1, 0.2, 0.3]));
        assert_eq!(first.uptime.unwrap().as_secs(), 90061);
        assert_eq!(first.temperature, Some(52.095));
        assert!(first.under_voltage);
        assert_eq!(first.containers, Some(2));
        assert_eq!(first.disks.len(), 1);

        write("proc/stat", "cpu  200 0 0 1200 0 0 0 0 0 0\n");
        write("sys/class/net/eth0/statistics/rx_bytes", "3000\n");
        let second = sampler.sample(start + Duration::from_secs(1));
        assert_eq!(second.cpu_percent, Some(25.0));
        let network = second.network.unwrap();
        assert_eq!(network.interface, "eth0");
        assert_eq!(network.link_mbps, Some(1000));
        assert_eq!(network.receive_rate, Some(2000.0));
        assert_eq!(network.transmit_rate, Some(0.0));
    }

    #[test]
    fn empty_system_yields_no_readings() {
        let root = tempfile::tempdir().unwrap();
        let snapshot = Sampler::new(root.path(), vec![]).sample(Instant::now());
        let expected = Snapshot {
            hostname: snapshot.hostname.clone(),
            ..Default::default()
        };
        assert_eq!(snapshot, expected);
    }
}
