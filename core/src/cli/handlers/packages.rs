//! `petal package list`: the project's dependency graph, its required host
//! interfaces and the packages available to it.

use std::path::PathBuf;

use crate::cli::print_json;
use crate::env::Env;

use super::make_env;

/// One node of the project's dependency graph, as `petal package list` shows it.
struct DepNode {
    /// The import name (the `[dependencies]` key).
    name: String,
    /// How the manifest says to get it — and, for an installed git package,
    /// the commit it is locked to.
    source: String,
    /// The package it resolved to, or why it did not.
    package: Result<DepPackage, String>,
    /// Its own dependencies; empty when this package was already shown.
    children: Vec<DepNode>,
    /// True when the package appears earlier in the graph (shown once).
    repeated: bool,
}

/// What a resolved dependency is.
struct DepPackage {
    name: String,
    version: Option<String>,
    root: PathBuf,
    requires: Vec<crate::package::Requirement>,
    /// `(commit, tree hash, vendored)` for a git package.
    locked: Option<(String, String, bool)>,
}

impl DepPackage {
    fn of(info: &crate::package::PackageInfo) -> DepPackage {
        DepPackage {
            name: info.name.clone(),
            version: info.version.clone(),
            root: info.root.clone(),
            requires: info.requires.clone(),
            locked: None,
        }
    }
}

/// The graph as the package manager resolves it from what is installed:
/// one version of each package, git packages at their locked commits.
fn installed_dependency_graph(
    graph: &crate::package_manager::InstalledGraph,
    owner: &crate::package_manager::InstalledNode,
    seen: &mut Vec<String>,
) -> Vec<DepNode> {
    let manifest = crate::package::Manifest::load(&owner.root).ok();
    owner
        .dependencies
        .iter()
        .map(|(key, package_name)| {
            let Some(node) = graph.package(package_name) else {
                return DepNode {
                    name: key.clone(),
                    source: String::new(),
                    package: Err(format!("package '{package_name}' is not in the graph")),
                    children: Vec::new(),
                    repeated: false,
                };
            };
            let source = if node.is_path {
                // A path reads best as the owner's manifest writes it.
                manifest
                    .as_ref()
                    .and_then(|m| m.dependencies.iter().find(|d| d.name == *key))
                    .map(|d| d.source.to_string())
                    .unwrap_or_else(|| node.source.clone())
            } else {
                node.source.clone()
            };
            let repeated = seen.contains(&node.name);
            let children = if repeated {
                Vec::new()
            } else {
                seen.push(node.name.clone());
                installed_dependency_graph(graph, node, seen)
            };
            DepNode {
                name: key.clone(),
                source,
                package: Ok(DepPackage {
                    name: node.name.clone(),
                    version: node.version.clone(),
                    root: node.root.clone(),
                    requires: node.requires.clone(),
                    locked: node.locked.clone(),
                }),
                children,
                repeated,
            }
        })
        .collect()
}

/// The graph manifest by manifest, for a project whose graph does not
/// resolve as a whole (something is not installed, or two packages
/// conflict): each dependency that does load is shown, the rest say why not.
fn dependency_graph(
    env: &Env,
    owner: &crate::package::PackageInfo,
    seen: &mut Vec<PathBuf>,
) -> Vec<DepNode> {
    let manifest = owner.root.join(crate::package::MANIFEST_FILE);
    env.project_dependencies(&manifest)
        .into_iter()
        .map(|(name, package)| {
            let source = owner
                .dependency(&name)
                .map(|d| d.source.to_string())
                .unwrap_or_default();
            let (children, repeated) = match &package {
                Ok(info) if seen.contains(&info.root) => (Vec::new(), true),
                Ok(info) => {
                    seen.push(info.root.clone());
                    (dependency_graph(env, info, seen), false)
                }
                Err(_) => (Vec::new(), false),
            };
            DepNode {
                name,
                source,
                package: package.map(|info| DepPackage::of(&info)),
                children,
                repeated,
            }
        })
        .collect()
}

/// Every `[requires]` of the project and of each package of its graph.
fn graph_requires(
    project: &crate::package::PackageInfo,
    graph: &[DepNode],
) -> Vec<crate::package::RequiredInterface> {
    fn add(
        name: &str,
        requires: &[crate::package::Requirement],
        out: &mut Vec<crate::package::RequiredInterface>,
    ) {
        for r in requires {
            let req = crate::package::RequiredInterface {
                interface: r.interface.clone(),
                version: r.version.clone(),
                package: name.to_string(),
            };
            if !out.contains(&req) {
                out.push(req);
            }
        }
    }
    fn walk(nodes: &[DepNode], out: &mut Vec<crate::package::RequiredInterface>) {
        for node in nodes {
            if let Ok(package) = &node.package {
                add(&package.name, &package.requires, out);
            }
            walk(&node.children, out);
        }
    }
    let mut out = Vec::new();
    add(&project.name, &project.requires, &mut out);
    walk(graph, &mut out);
    out.sort_by(|a, b| (&a.interface, &a.package).cmp(&(&b.interface, &b.package)));
    out
}

pub(super) fn requires_json(requires: &[crate::package::RequiredInterface]) -> serde_json::Value {
    serde_json::Value::Array(
        requires
            .iter()
            .map(|r| {
                serde_json::json!({
                    "interface": r.interface,
                    "version": r.version.to_string(),
                    "package": r.package,
                })
            })
            .collect(),
    )
}

fn requirements_json(requires: &[crate::package::Requirement]) -> serde_json::Value {
    serde_json::Value::Array(
        requires
            .iter()
            .map(|r| serde_json::json!({ "interface": r.interface, "version": r.version.to_string() }))
            .collect(),
    )
}

fn own_requires_json(info: &crate::package::PackageInfo) -> serde_json::Value {
    requirements_json(&info.requires)
}

fn dep_nodes_json(nodes: &[DepNode]) -> serde_json::Value {
    serde_json::Value::Array(
        nodes
            .iter()
            .map(|n| match &n.package {
                Ok(package) => {
                    let mut row = serde_json::json!({
                        "name": n.name,
                        "source": n.source,
                        "package": package.name,
                        "version": package.version,
                        "root": package.root.display().to_string(),
                        "requires": requirements_json(&package.requires),
                        "repeated": n.repeated,
                        "dependencies": dep_nodes_json(&n.children),
                    });
                    if let Some((commit, tree, vendored)) = &package.locked {
                        row["commit"] = commit.clone().into();
                        row["tree"] = tree.clone().into();
                        row["vendored"] = (*vendored).into();
                    }
                    row
                }
                Err(e) => serde_json::json!({
                    "name": n.name,
                    "source": n.source,
                    "error": e,
                }),
            })
            .collect(),
    )
}

fn print_dep_nodes(nodes: &[DepNode], depth: usize) {
    let pad = "    ".repeat(depth);
    for n in nodes {
        match &n.package {
            Ok(package) => {
                let renamed = if package.name == n.name {
                    String::new()
                } else {
                    format!(" = {}", package.name)
                };
                println!(
                    "{pad}{}{renamed}{}  ({}){}",
                    n.name,
                    package.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default(),
                    n.source,
                    if n.repeated { "  (shown above)" } else { "" },
                );
                if !n.repeated && !package.requires.is_empty() {
                    println!(
                        "{pad}    requires: {}",
                        package
                            .requires
                            .iter()
                            .map(|r| format!("{} {}", r.interface, r.version))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
            Err(e) => println!("{pad}{}  ({})  UNRESOLVED: {e}", n.name, n.source),
        }
        print_dep_nodes(&n.children, depth + 1);
    }
}

/// `petal package list [--json] [path]`: the project's resolved dependency graph
/// and required host interfaces, what the `-I` directories make available,
/// and the packages bundled in the binary.
pub fn handle_packages(json: bool, path: Option<&str>, include_dirs: &[PathBuf]) {
    let mut env = make_env(include_dirs);
    // This command reports what is there; it fetches nothing.
    env.set_install_on_demand(false);
    let packages = env.packages();
    // Manifests that looked like packages and would not load. A `-I` one is
    // already fatal in `make_env`; these are the ambient `PETAL_PATH` ones,
    // which are deliberately non-fatal — but this is the command whose whole
    // job is to say what is available, so a library missing because its
    // manifest is malformed has to be reported rather than simply absent.
    let mut problems: Vec<String> = env
        .package_errors()
        .iter()
        .chain(env.ambient_package_errors())
        .map(|e| e.to_string())
        .collect();

    // The project: the nearest petal.toml at or above the path given (a file
    // or a directory), or the working directory.
    let start = path
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let probe = if crate::source_fs::is_dir(&start) {
        start.join(crate::package::MANIFEST_FILE)
    } else {
        start
    };
    let project = match env.project_of(&probe) {
        Ok(project) => project,
        Err(e) => {
            problems.push(e);
            None
        }
    };
    let graph = project.as_ref().map(|p| {
        let installed = match crate::package_manager::registered() {
            Some(pm) => pm.installed_graph(&p.root),
            None => Err("this build of petal has no package manager".to_string()),
        };
        match installed {
            Ok(resolved) => {
                let mut seen = vec![resolved.project().name.clone()];
                installed_dependency_graph(&resolved, resolved.project(), &mut seen)
            }
            Err(e) => {
                problems.push(format!("the dependency graph does not resolve: {e}"));
                let mut seen = vec![p.root.clone()];
                dependency_graph(&env, p, &mut seen)
            }
        }
    });
    let locked = project
        .as_ref()
        .is_some_and(|p| crate::source_fs::is_file(p.root.join(crate::package_manager::LOCK_FILE)));
    let requires = project
        .as_ref()
        .zip(graph.as_ref())
        .map(|(p, g)| graph_requires(p, g))
        .unwrap_or_default();
    let bundled = Env::bundled_packages();
    let is_builtin = |name: &str| {
        name == crate::bundled::CORE_PACKAGE || crate::bundled::BUILTIN_PACKAGES.contains(&name)
    };

    if json {
        let rows: Vec<serde_json::Value> = packages
            .iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name,
                    "version": p.version,
                    "root": p.root.display().to_string(),
                    "module_dir": p.module_dir.display().to_string(),
                    "modules": p.modules,
                    "requires": own_requires_json(p),
                })
            })
            .collect();
        let bundled_rows: Vec<serde_json::Value> = bundled
            .iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name,
                    "version": p.version,
                    "modules": p.modules,
                    "builtin": is_builtin(&p.name),
                    "requires": own_requires_json(p),
                })
            })
            .collect();
        let project_json = match (&project, &graph) {
            (Some(p), Some(g)) => serde_json::json!({
                "name": p.name,
                "version": p.version,
                "root": p.root.display().to_string(),
                "module_dir": p.module_dir.display().to_string(),
                "modules": p.modules,
                "requires": own_requires_json(p),
                "dependencies": dep_nodes_json(g),
                "locked": locked,
                "required_interfaces": requires_json(&requires),
            }),
            _ => serde_json::Value::Null,
        };
        print_json(&serde_json::json!({
            "project": project_json,
            "packages": rows,
            "bundled": bundled_rows,
            "errors": problems,
        }));
        return;
    }
    for problem in &problems {
        eprintln!("warning: {problem}");
    }
    if let (Some(p), Some(graph)) = (&project, &graph) {
        println!("project {}  {}", p.label(), p.root.display());
        if graph.is_empty() {
            println!("    (no dependencies)");
        }
        print_dep_nodes(graph, 1);
        if requires.is_empty() {
            println!("requires no host interfaces");
        } else {
            println!("requires host interfaces:");
            for r in &requires {
                println!("    {} {}  (package {})", r.interface, r.version, r.package);
            }
        }
        println!();
    }
    // A project's dependencies listed above are packages too: the hint is
    // only for a listing with nothing in it.
    let listed_deps = graph.as_ref().is_some_and(|g| !g.is_empty());
    if packages.is_empty() && !listed_deps {
        println!("No packages found on the search path. Point -I at a directory holding a");
        println!("petal.toml, or at a directory of such libraries.");
    }
    for package in &packages {
        println!("{}  {}", package.label(), package.root.display());
        for module in &package.modules {
            println!("    {}/{}", package.name, module);
        }
    }
    println!();
    println!("bundled in this binary:");
    for package in &bundled {
        let mut notes: Vec<String> = Vec::new();
        if is_builtin(&package.name) {
            notes.push("builtins".to_string());
        }
        if !package.requires.is_empty() {
            notes.push(format!(
                "requires {}",
                package
                    .requires
                    .iter()
                    .map(|r| format!("{} {}", r.interface, r.version))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        println!(
            "    {}{}",
            package.label(),
            if notes.is_empty() {
                String::new()
            } else {
                format!("  ({})", notes.join("; "))
            }
        );
    }
}
