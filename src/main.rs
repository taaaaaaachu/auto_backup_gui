use auto_backup::{app, config, update};

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};

use auto_backup::progress::{format_size, Event, Output};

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
            let config = config.map(|c| config::Config::load(&c)).transpose()?;
            let work_dir = config
                .as_ref()
                .map_or_else(|| config::work_dir(Path::new(""), None), |c| c.work_dir());
            out.open_log(
                &config
                    .as_ref()
                    .map_or_else(|| config::log_path(Path::new(""), None), |c| c.log_path()),
            )?;
            app::restore(&work_dir, &input, &output, &mut out)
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
