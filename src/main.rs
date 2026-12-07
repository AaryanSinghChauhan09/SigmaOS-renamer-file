//! SigmaOS-renamer-file — bulk rename CLI.
//!
//! Commands:
//!   preview <paths...> [--find X --replace Y] [--number P:S:ST:W:X]
//!           [--case lower|upper|title|sentence] [--trim [collapse]]
//!           [--insert TEXT@POS] [--ext-only]
//!   apply  <paths...> [same rule opts]   perform renames (conflict-checked)
//!   name <filename> [rule opts]          preview single name
//!
//! Paths may be files or directories (non-recursive).

use sigmaos_renamer_file::{
    detect_conflicts, preview_name, CaseKind, PlanBuilder, PlanStats, RenameRule,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn collect_paths(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for a in args {
        let p = PathBuf::from(a);
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                for e in rd.flatten() {
                    let ep = e.path();
                    if ep.is_file() {
                        out.push(ep);
                    }
                }
            }
        } else {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn parse_rules(args: &[String]) -> Result<Vec<RenameRule>, String> {
    let mut rules = Vec::new();
    let mut pending_find: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--find" => {
                let Some(f) = args.get(i + 1) else {
                    return Err("--find needs value".into());
                };
                pending_find = Some(f.clone());
                i += 2;
            }
            "--replace" => {
                let (Some(r), Some(f)) = (args.get(i + 1), pending_find.take()) else {
                    return Err("--replace needs value and preceding --find".into());
                };
                rules.push(RenameRule::FindReplace {
                    find: f,
                    replace: r.clone(),
                });
                i += 2;
            }
            "--number" => {
                // prefix:start:step:width:suffix
                let Some(spec) = args.get(i + 1) else {
                    return Err("--number needs spec".into());
                };
                let p: Vec<&str> = spec.split(':').collect();
                if p.len() != 5 {
                    return Err("--number spec = prefix:start:step:width:suffix".into());
                }
                rules.push(RenameRule::Numbering {
                    prefix: p[0].into(),
                    start: p[1].parse().map_err(|_| "bad start")?,
                    step: p[2].parse().map_err(|_| "bad step")?,
                    width: p[3].parse().map_err(|_| "bad width")?,
                    suffix: p[4].into(),
                });
                i += 2;
            }
            "--case" => {
                let Some(c) = args.get(i + 1) else {
                    return Err("--case needs value".into());
                };
                let k = match c.as_str() {
                    "lower" => CaseKind::Lower,
                    "upper" => CaseKind::Upper,
                    "title" => CaseKind::TitleCase,
                    "sentence" => CaseKind::SentenceCase,
                    _ => return Err(format!("bad case '{c}'")),
                };
                rules.push(RenameRule::Case(k));
                i += 2;
            }
            "--trim" => {
                let collapse = args.get(i + 1).is_some_and(|s| s == "collapse");
                rules.push(RenameRule::Trim {
                    collapse_inner: collapse,
                });
                i += if collapse { 2 } else { 1 };
            }
            "--insert" => {
                let Some(spec) = args.get(i + 1) else {
                    return Err("--insert needs TEXT@POS".into());
                };
                let Some((t, p)) = spec.rsplit_once('@') else {
                    return Err("--insert spec = TEXT@POS".into());
                };
                rules.push(RenameRule::Insert {
                    text: t.into(),
                    position: p.parse().map_err(|_| "bad pos")?,
                });
                i += 2;
            }
            _ => i += 1,
        }
    }
    if pending_find.is_some() {
        return Err("--find without --replace".into());
    }
    Ok(rules)
}

fn split_paths_rules(args: &[String]) -> (Vec<String>, Vec<String>) {
    let mut paths = Vec::new();
    let mut rules = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i].starts_with("--") {
            // copy flag + its values heuristically: known value-flags consume 1-2
            let flag = args[i].clone();
            rules.push(flag);
            i += 1;
            let nargs = match rules.last().unwrap().as_str() {
                "--find" | "--replace" => 1,
                "--number" | "--case" | "--insert" => 1,
                "--trim" if args.get(i).is_some_and(|s| s == "collapse") => 1,
                "--trim" => 0,
                _ => 0,
            };
            for _ in 0..nargs {
                if i < args.len() {
                    rules.push(args[i].clone());
                    i += 1;
                }
            }
        } else {
            paths.push(args[i].clone());
            i += 1;
        }
    }
    (paths, rules)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: renamer-file preview|apply|name <paths...> [rule opts]");
        return ExitCode::from(2);
    }
    let fail = |e: String| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    };
    let cmd = args[0].as_str();
    if cmd == "name" {
        let Some(file) = args.get(1) else {
            return ExitCode::from(2);
        };
        let rules = match parse_rules(&args[2..]) {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        let name = Path::new(file)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(file);
        println!("{}", preview_name(name, &rules, 0));
        return ExitCode::SUCCESS;
    }
    let (paths_args, rule_args) = split_paths_rules(&args[1..]);
    if paths_args.is_empty() {
        eprintln!("no paths given");
        return ExitCode::from(2);
    }
    let rules = match parse_rules(&rule_args) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let paths = collect_paths(&paths_args);
    if paths.is_empty() {
        return fail("no files matched".into());
    }
    let mut builder = PlanBuilder::new();
    for r in rules {
        builder = match builder.add_rule(r) {
            Ok(b) => b,
            Err(e) => return fail(e.to_string()),
        };
    }
    let plan = match builder.build(&paths) {
        Ok(p) => p,
        Err(e) => return fail(e.to_string()),
    };
    let conflicts = detect_conflicts(&plan);
    if !conflicts.is_empty() {
        for c in &conflicts {
            eprintln!("conflict: {c}");
        }
        return fail(format!("{} conflict(s)", conflicts.len()));
    }
    let stats = PlanStats::from_plan(&plan);
    match cmd {
        "preview" => {
            println!("{}", plan.preview());
            println!(
                "-- {} changed, {} unchanged of {}",
                stats.changed, stats.unchanged, stats.total
            );
            ExitCode::SUCCESS
        }
        "apply" => {
            let mut done = 0;
            for e in plan.entries() {
                if e.original == e.proposed {
                    continue;
                }
                match std::fs::rename(&e.original, &e.proposed) {
                    Ok(()) => {
                        println!("{} -> {}", e.original.display(), e.proposed.display());
                        done += 1;
                    }
                    Err(err) => return fail(format!("{}: {err}", e.original.display())),
                }
            }
            println!("applied {done} rename(s)");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("unknown command: {cmd}");
            ExitCode::from(2)
        }
    }
}
