//! `recount experiment`: see [`crate::friction::experiment`].

use std::io;

use anyhow::Result;

use super::EXIT_OK;
use crate::cli::ExperimentArgs;
use crate::friction::experiment;

pub fn run(args: &ExperimentArgs, json: bool) -> Result<u8> {
    let r = experiment::experiment(
        &args.exports,
        &args.metric,
        args.better,
        &args.by,
        args.id.as_deref(),
    )?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        let _ = experiment::digest(&r, &mut io::stderr().lock());
    } else {
        experiment::digest(&r, &mut io::stdout().lock())?;
    }
    Ok(EXIT_OK)
}
