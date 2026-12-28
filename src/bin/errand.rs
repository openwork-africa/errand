use errand::converse::Converse;
use errand::{agent, config, managed};
use std::env;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    // Metadata queries must never fall through to the default shell task.
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--version" | "-V"))
    {
        println!("errand {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!(
            "Usage: errand [--model ID] [--region REGION] [--max-tokens N] [PROMPT | --messages-stdin]"
        );
        println!("       errand --version | -V");
        println!("Positional prompts allow shell access. Stdin JSON requires explicit allowShell.");
        return;
    }
    let mut llm = config::llm();
    let mut prompt = config::DEFAULT_PROMPT.to_string();

    let stdin_mode = args.iter().any(|arg| arg == "--messages-stdin");
    let mut i = 0;
    while i < args.len() {
        let has_value = args
            .get(i + 1)
            .is_some_and(|v| !stdin_mode || !v.starts_with("--"));
        match args[i].as_str() {
            "--messages-stdin" => {}
            "--region" if has_value => {
                llm.region = args[i + 1].clone();
                i += 1;
            }
            "--model" if has_value => {
                llm.model = args[i + 1].clone();
                i += 1;
            }
            "--max-tokens" if has_value => {
                llm.max_tokens = args[i + 1].parse().unwrap_or(llm.max_tokens);
                i += 1;
            }
            _ if stdin_mode => {
                eprintln!("invalid arguments for --messages-stdin");
                std::process::exit(2);
            }
            flag if flag.starts_with("--") => {}
            positional => prompt = positional.to_string(),
        }
        i += 1;
    }

    if stdin_mode {
        match managed::run(llm, std::io::stdin().lock()) {
            Ok(result) => println!("{result}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let converse = Converse::new(
        config::api_key(),
        llm.api.clone(),
        llm.base_url(),
        llm.model,
        llm.max_tokens,
    );
    if let Err(e) = agent::run(&converse, &prompt) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
