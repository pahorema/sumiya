//! The licences of the crates in the program, as their authors wrote them.
use crate::{
    dist::{PACKAGES, Target},
    root,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use sumiya_core::{Context, ErrorKind, Result, ensure};

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}
#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    license: Option<String>,
    license_file: Option<PathBuf>,
    repository: Option<String>,
    manifest_path: PathBuf,
    source: Option<String>,
}
#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}
#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dep>,
}
#[derive(Deserialize)]
struct Dep {
    pkg: String,
    dep_kinds: Vec<Kind>,
}
#[derive(Deserialize)]
struct Kind {
    kind: Option<String>,
}

fn texts(package: &Package) -> Vec<String> {
    let folder = package.manifest_path.parent().unwrap_or(Path::new("."));
    let mut files: Vec<PathBuf> = package
        .license_file
        .iter()
        .map(|f| folder.join(f))
        .collect();
    // A crate of a larger repository may keep its licence one or two folders above.
    for place in folder.ancestors().take(3) {
        for entry in fs::read_dir(place).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
            let wanted = [
                "LICENSE",
                "LICENCE",
                "COPYING",
                "NOTICE",
                "UNLICENSE",
                "COPYRIGHT",
            ];
            if wanted.iter().any(|w| name.starts_with(w)) && entry.path().is_file() {
                files.push(entry.path());
            }
        }
        if !files.is_empty() {
            break;
        }
    }
    files.sort();
    files.dedup();
    let read = |f: &PathBuf| {
        fs::read(f)
            .ok()
            .map(|raw| String::from_utf8_lossy(&raw).replace("\r\n", "\n"))
    };
    files
        .iter()
        .filter_map(read)
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

pub fn write(output: &Path, target: &Target) -> Result<()> {
    let made = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .current_dir(root()?)
        .args([
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            target.triple,
        ])
        .output()?;
    ensure!(
        made.status.success(),
        Internal,
        "cargo metadata: {}",
        String::from_utf8_lossy(&made.stderr)
    );
    let all: Metadata = serde_json::from_slice(&made.stdout)?;
    let nodes: HashMap<&str, &Node> = all
        .resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let programs = PACKAGES;
    let mut waiting: Vec<&str> = all
        .packages
        .iter()
        .filter(|p| p.source.is_none() && programs.contains(&p.name.as_str()))
        .map(|p| p.id.as_str())
        .collect();
    ensure!(
        waiting.len() == programs.len(),
        Internal,
        "the programs are not in the workspace"
    );
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    while let Some(id) = waiting.pop() {
        if !seen.insert(id) {
            continue;
        }
        // What only builds or tests the program is not part of it.
        let node = nodes
            .get(id)
            .or_kind(ErrorKind::Internal, "package without a node")?;
        let linked = |d: &&Dep| d.dep_kinds.iter().any(|k| k.kind.is_none());
        waiting.extend(node.deps.iter().filter(linked).map(|d| d.pkg.as_str()));
    }
    let mut crates: Vec<&Package> = all
        .packages
        .iter()
        .filter(|p| p.source.is_some() && seen.contains(p.id.as_str()))
        .collect();
    crates.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let mut out = String::from("Crates that are part of Sumiya, with their licences.\n\n");
    let mut by_text: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &crates {
        let title = format!("{} {}", p.name, p.version);
        out.push_str(&format!(
            "{title}  {}  {}\n",
            p.license.as_deref().unwrap_or("see below"),
            p.repository.as_deref().unwrap_or_default()
        ));
        for text in texts(p) {
            by_text.entry(text).or_default().push(title.clone());
        }
    }
    let mut blocks: Vec<(Vec<String>, String)> =
        by_text.into_iter().map(|(t, names)| (names, t)).collect();
    blocks.sort();
    for (names, text) in blocks {
        out.push_str(&format!(
            "\n\n{}\n{}\n{}\n\n{text}\n",
            "=".repeat(80),
            names.join(", "),
            "-".repeat(80)
        ));
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(output, out)?;
    println!("{} crates", crates.len());
    Ok(())
}
