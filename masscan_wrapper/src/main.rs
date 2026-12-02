use std::{collections::HashSet, net::Ipv4Addr, time::Duration};

use clap::Parser;
use proto::api::{AddAddrRequest, AddTargetListRequest, LoginRequest, api_client::ApiClient};
use tonic::{
    Request,
    transport::{Channel, ClientTlsConfig},
};

const DEFAULT_PORT: u16 = 25565;
// See docs/adr/0002-deployment-boundaries-and-grpc-transport.md#grpc-and-authentication
const BATCH_SIZE: usize = 5000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = "Import IPs from a masscan output file and submit them to the backend over gRPC"
)]
struct Args {
    /// Backend gRPC endpoint, e.g. http://127.0.0.1:3000 or https://example.com:443
    #[arg(short, long)]
    endpoint: String,

    /// Password for API login (prefer MINESEARCH_PASSWORD: arguments are visible in ps)
    #[arg(short, long, env = "MINESEARCH_PASSWORD", hide_env_values = true)]
    password: String,

    /// Path to masscan -oG output file
    #[arg(short, long)]
    file: String,

    /// ID of the worker that should run the imported scans
    #[arg(short, long)]
    worker: String,
}

async fn connect(endpoint: &str) -> anyhow::Result<Channel> {
    let mut ep = Channel::from_shared(endpoint.to_string())?.connect_timeout(CONNECT_TIMEOUT);
    if endpoint.starts_with("https") {
        ep = ep.tls_config(ClientTlsConfig::new().with_webpki_roots())?;
    }
    Ok(ep.connect().await?)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    if args.endpoint.starts_with("http://") {
        eprintln!("[!] Warning: plain http sends the password unencrypted");
    }
    println!("[*] Connecting to {}...", args.endpoint);
    let channel = connect(&args.endpoint).await?;
    let mut client = ApiClient::new(channel);

    println!("[*] Logging in...");
    let token = client
        .login(LoginRequest {
            password: args.password,
        })
        .await
        .map_err(|e| anyhow::anyhow!("login failed: {}", e.message()))?
        .into_inner()
        .token;
    println!("[+] Logged in successfully.");

    println!("[*] Reading masscan output from {}...", args.file);
    let contents = std::fs::read_to_string(&args.file)?;
    let ips = parse_masscan_output(&contents);
    println!("[+] Found {} IPs.", ips.len());

    if ips.is_empty() {
        println!("[*] Nothing to do.");
        println!(
            "[!] Tip: Generate an input file with:\n    \
             sudo masscan <range> -p25565 --rate 10000 -oG output.txt\n    \
             Then re-run this tool with --file output.txt"
        );
        return Ok(());
    }

    print!(
        "\nAdd these {} IP(s) to {}? [y/N] ",
        ips.len(),
        args.endpoint
    );
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut input = String::new();
    std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut input)?;
    if input.trim().to_lowercase() != "y" {
        println!("[-] Aborted.");
        return Ok(());
    }

    let total = ips.len();
    let mut submitted = 0;
    for batch in ips.chunks(BATCH_SIZE) {
        let targets = batch
            .iter()
            .map(|addr| AddAddrRequest {
                addr: addr.clone(),
                quick: false,
                worker_id: args.worker.clone(),
            })
            .collect();
        let mut req = Request::new(AddTargetListRequest {
            targets,
            worker_id: args.worker.clone(),
        });
        req.metadata_mut()
            .insert("authorization", format!("Bearer {token}").parse()?);
        client.add_target_list(req).await.map_err(|e| {
            anyhow::anyhow!(
                "import failed after {submitted}/{total} targets: {}",
                e.message()
            )
        })?;
        submitted += batch.len();
        println!("[*] Submitted {submitted}/{total}");
    }

    println!("[*] Done.");
    Ok(())
}

fn parse_masscan_output(output: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut addrs = Vec::new();
    for line in output.lines().filter(|l| !l.starts_with('#')) {
        for addr in parse_line(line) {
            if seen.insert(addr.clone()) {
                addrs.push(addr);
            }
        }
    }
    addrs
}

fn parse_line(line: &str) -> Vec<String> {
    let Some((_, after_host)) = line.split_once("Host: ") else {
        return Vec::new();
    };
    let Some(ip) = after_host
        .split_whitespace()
        .next()
        .and_then(|ip| ip.parse::<Ipv4Addr>().ok())
    else {
        return Vec::new();
    };
    let Some((_, ports)) = after_host.split_once("Ports: ") else {
        return vec![ip.to_string()];
    };
    ports
        .split([',', ' ', '\t'])
        .filter_map(open_tcp_port)
        .map(|port| match port {
            DEFAULT_PORT => ip.to_string(),
            port => format!("{ip}:{port}"),
        })
        .collect()
}

fn open_tcp_port(entry: &str) -> Option<u16> {
    let mut fields = entry.split('/');
    let port = fields.next()?.parse().ok()?;
    (fields.next()? == "open" && fields.next()? == "tcp").then_some(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "Timestamp: 1771711220\tHost: 8.8.8.8 ()\tPorts: 25565/open/tcp//unknown//";

    #[test]
    fn default_port_is_a_bare_ip() {
        assert_eq!(parse_masscan_output(LINE), vec!["8.8.8.8"]);
    }

    #[test]
    fn other_ports_are_preserved() {
        let line = "Host: 8.8.8.8 () Ports: 25566/open/tcp//unknown//";
        assert_eq!(parse_masscan_output(line), vec!["8.8.8.8:25566"]);
    }

    #[test]
    fn multiple_ports_on_one_line_are_all_read() {
        let line = "Host: 8.8.8.8 () Ports: 25565/open/tcp//a//, 25566/open/tcp//b//";
        assert_eq!(parse_masscan_output(line), vec!["8.8.8.8", "8.8.8.8:25566"]);
    }

    #[test]
    fn duplicates_are_removed_in_order() {
        let input = format!("{LINE}\nHost: 1.1.1.1 ()\n{LINE}");
        assert_eq!(parse_masscan_output(&input), vec!["8.8.8.8", "1.1.1.1"]);
    }

    #[test]
    fn comments_and_malformed_hosts_are_skipped() {
        let input = "# masscan\nHost: not-an-ip ()\nHost: 999.1.1.1 ()\nHost: \nrandom";
        assert!(parse_masscan_output(input).is_empty());
    }

    #[test]
    fn closed_and_udp_ports_are_skipped() {
        let input = "Host: 8.8.8.8 () Ports: 25565/closed/tcp//x//\n\
                     Host: 9.9.9.9 () Ports: 25565/open/udp//x//";
        assert!(parse_masscan_output(input).is_empty());
    }

    #[test]
    fn host_without_ports_uses_default() {
        assert_eq!(parse_masscan_output("Host: 8.8.8.8 ()"), vec!["8.8.8.8"]);
    }
}
