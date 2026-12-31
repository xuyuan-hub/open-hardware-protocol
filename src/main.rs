use anyhow::Result;
use clap::Parser;
use open_hardware_protocol::{Gateway, PROTOCOL, VERSION, catalog::Catalog, mcp, public_error};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    about = "Open Hardware Protocol • MCP stdio gateway. Offline simulation unless --config is set."
)]
struct Args {
    #[arg(long, conflicts_with = "demo")]
    config: Option<PathBuf>,
    /// Validate templates and configuration without opening any port or database.
    #[arg(long,conflicts_with_all=["demo","release_held"])]
    check: bool,
    /// Allow only operations explicitly listed in the local configuration.
    #[arg(long, requires = "config")]
    enable_control: bool,
    /// Export only public tool and device descriptions, without opening a connection.
    #[arg(long, conflicts_with_all=["check","call","demo","release_held"])]
    catalog: bool,
    /// Read one OHP request from stdin. Emit one result or a public error.
    #[arg(long,conflicts_with_all=["demo","release_held","check"])]
    call: bool,
    /// Run all embedded calls in the offline simulator.
    #[arg(long)]
    demo: bool,
    /// After physical inspection, unlock a crashed or uncertain job without replaying it.
    #[arg(long, requires = "config", conflicts_with = "enable_control")]
    release_held: Option<uuid::Uuid>,
}
fn run(a: Args) -> Result<()> {
    if a.check || a.catalog {
        let data = a
            .config
            .map(|p| -> Result<Value> { Ok(serde_json::from_slice(&std::fs::read(p)?)?) })
            .transpose()?;
        let c = Catalog::new(data.as_ref(), a.enable_control)?;
        if a.catalog {
            println!(
                "{}",
                json!({"protocol":PROTOCOL,"targets":c.targets,"tools":c.tools})
            );
            return Ok(());
        }
        println!(
            "{}",
            json!({"version":VERSION,"protocol":PROTOCOL,"targets":c.targets.len(),"tools":c.tools.len(),"simulation":c.simulation})
        );
        return Ok(());
    }
    let g = Gateway::open(a.config.as_deref(), a.enable_control)?;
    if a.call {
        use std::io::Read;
        let request: Value =
            serde_json::from_reader(std::io::stdin().lock().take(64 * 1024 * 1024))?;
        println!("{}", open_hardware_protocol::exchange::reply(&g, &request));
    } else if let Some(rid) = a.release_held {
        g.release_held(&rid.to_string())?;
        println!("Released {rid} after inspection. No command was sent.");
    } else if a.demo {
        let calls: Vec<Value> = serde_json::from_str(include_str!("../examples/calls.json"))?;
        for req in calls {
            println!(
                "{}",
                g.call(req["name"].as_str().unwrap(), &req["arguments"])?
            );
        }
    } else {
        mcp::serve(&g)?;
    }
    Ok(())
}
fn main() {
    if let Err(e) = run(Args::parse()) {
        eprintln!("{}", public_error(&e));
        std::process::exit(1);
    }
}
