//! Manual smoke-test CLI.
//! Usage: rf_cloud_cli <config.toml> <profile> <ls|buckets|get|put|rm|presign> [args...]
use rf_cloud::{Client, Config};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: {} <config.toml> <profile> <buckets|ls [prefix]|get <key> <dest>|put <src> <key>|rm <key>|presign <key>>", args[0]);
        std::process::exit(2);
    }
    let cfg = Config::load(Path::new(&args[1])).unwrap_or_else(|e| die(e));
    let profile = cfg.get(&args[2]).cloned().unwrap_or_else(|| {
        eprintln!("profile '{}' not found", args[2]);
        std::process::exit(2)
    });
    let client = Client::new(profile).unwrap_or_else(|e| die(e));
    let result = run(&client, &args[3..]);
    if let Err(e) = result { die(e); }
}
fn die(e: rf_cloud::Error) -> ! {
    eprintln!("error: {e}");
    std::process::exit(1)
}
fn run(c: &Client, a: &[String]) -> rf_cloud::Result<()> {
    match a[0].as_str() {
        "buckets" => {
            for b in c.list_buckets()? { println!("{b}"); }
        }
        "ls" => {
            let prefix = a.get(1).map(|s| s.as_str()).unwrap_or("");
            for o in c.list_all(None, prefix)? {
                println!("{:>12}  {}", o.size, o.key);
            }
        }
        "get" => {
            let n = c.download_file(None, &a[1], Path::new(&a[2]))?;
            println!("downloaded {n} bytes");
        }
        "put" => {
            c.upload_file(None, &a[2], Path::new(&a[1]))?;
            println!("uploaded {}", a[2]);
        }
        "rm" => c.delete_object(None, &a[1])?,
        "presign" => println!("{}", c.presign("GET", None, &a[1], 3600)?),
        other => {
            eprintln!("unknown command {other}");
            std::process::exit(2);
        }
    }
    Ok(())
}
