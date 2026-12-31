use anyhow::Result;
use clap::{Parser, Subcommand};
use open_hardware_protocol::local;
use serde_json::Value;
use std::{fs, io::Write, path::PathBuf};
#[derive(Parser)]
#[command(
    version,
    about = "Local device inventory, camera setup and offline label preview"
)]
struct Cli {
    #[command(subcommand)]
    command: Task,
}
#[derive(Subcommand)]
enum Task {
    /// Read local devices and portable hardware IDs without enrolling them.
    Discover,
    Ports,
    Queues,
    BuildCamera,
    Cameras,
    /// Accept either label params or a complete tool call. Never prints.
    Preview {
        input: PathBuf,
        output: PathBuf,
    },
}
fn main() -> Result<()> {
    match Cli::parse().command {
        Task::Discover => println!("{}", local::discover()?),
        Task::Ports => println!("{}", serde_json::to_string_pretty(&local::serial_ports()?)?),
        Task::Queues => println!("{}", local::queues()?),
        Task::Cameras => println!("{}", serde_json::to_string_pretty(&local::list_cameras()?)?),
        Task::BuildCamera => {
            local::build_camera()?;
            println!("{}", local::camera_helper()?.display());
        }
        Task::Preview { input, output } => {
            let v: Value = serde_json::from_slice(&fs::read(input)?)?;
            let bytes = local::preview(
                v.pointer("/arguments/params")
                    .or_else(|| v.get("params"))
                    .unwrap_or(&v),
            )?;
            fs::File::create_new(output)?.write_all(&bytes)?;
        }
    }
    Ok(())
}
