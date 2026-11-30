mod app;
mod archive;
mod config;
mod manifest;
mod paths;
mod progress;
mod update;
#[cfg(windows)]
mod vss;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::progress::{format_size, Event, Output};

#[derive(Debug, Parser)]
#[command(name = "auto_backup")]
#[command(about = "Create and restore split tar.zst directory backups.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Backup {
        #[arg(short, long)]
        config: PathBuf,
    },
    Restore {
        /// 省略時は作業フォルダ・ログを既定値で動かす
        #[arg(short, long)]
        config: Option<PathBuf>,
        #[arg(short, long)]
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// GitHub Release の最新版に自分自身を置き換える
    Update,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut out = Output::new(|event| match event {
        Event::Log(_, message) => println!("{message}"),
        Event::Start { label, total } => match total {
            Some(total) => println!("{label}: {}", format_size(total)),
            None => println!("{label}..."),
        },
        _ => {}
    });

    let result = match cli.command {
        Command::Backup { config } => {
            let config = config::Config::load(&config)?;
            out.open_log(&config.log_path())?;
            app::backup(&config, &mut out).map(|_| ())
        }
        Command::Restore {
            config,
            input,
            output,
        } => {
            let config = config::RestoreConfig::load(config.as_ref())?;
            out.open_log(&config.log_path())?;
            app::restore(&config.work_dir(), &input, &output, &mut out)
        }
        Command::Update => {
            match update::run()? {
                Some(version) => println!("updated to {version}"),
                None => println!("already up to date"),
            }
            Ok(())
        }
    };
    if let Err(error) = &result {
        out.error(&format!("{error:#}"));
    }
    result
}
