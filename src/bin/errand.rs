use errand::converse::Converse;
use errand::{agent, config};
use std::env;

fn main() {
    let token = config::api_key();

    let mut llm = config::llm();
    let mut prompt = config::DEFAULT_PROMPT.to_string();

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--region" if i + 1 < args.len() => {
                llm.region = args[i + 1].clone();
                i += 1;
            }
            "--model" if i + 1 < args.len() => {
                llm.model = args[i + 1].clone();
                i += 1;
            }
            "--max-tokens" if i + 1 < args.len() => {
                llm.max_tokens = args[i + 1].parse().unwrap_or(llm.max_tokens);
                i += 1;
            }
            flag if flag.starts_with("--") => {}
            positional => prompt = positional.to_string(),
        }
        i += 1;
    }

    let converse = Converse::new(token, llm.api.clone(), llm.base_url(), llm.model, llm.max_tokens);
    if let Err(e) = agent::run(&converse, &prompt) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
