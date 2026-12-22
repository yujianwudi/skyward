use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub mod modprobe;

/// Where a module source's files are in the recovery: the vendor_boot
/// ramdisk's modules under /lib/modules, and the vendor_dlkm, vendor and
/// system_dlkm partitions where they are mounted.
pub fn source_dir(source: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(match source {
        "vendor_boot" => "/lib/modules",
        "vendor_dlkm" => "/vendor_dlkm/lib/modules",
        "vendor" => "/vendor/lib/modules",
        "system_dlkm" => {
            let base = Path::new("/system_dlkm");
            let release = fs::read_to_string("/proc/sys/kernel/osrelease").context("read the running kernel release")?;
            return Ok(system_tree(base, release.trim()));
        }
        _ => bail!("unknown module source {source:?}"),
    }))
}

/// GKI modules may be installed under <release>/kernel/... with their
/// index at <release>/modules.dep. Never borrow another kernel's index.
fn system_tree(root: &Path, release: &str) -> PathBuf {
    let base = root.join("lib/modules");
    let versioned = base.join(release);
    let flat = root.join("flatten/lib/modules");
    if versioned.join("modules.dep").is_file() {
        versioned
    } else if !base.join("modules.dep").is_file() && flat.join("modules.dep").is_file() {
        // Some of the original devices provide only this flattened tree.
        flat
    } else {
        base
    }
}

/// Return both the root owning modules.dep and the actual module. The
/// first configured source wins, for requested modules and dependencies.
pub fn locate<'a>(dirs: &'a [PathBuf], file: &str) -> Option<(&'a Path, PathBuf)> {
    dirs.iter().find_map(|dir| {
        let direct = dir.join(file);
        if direct.is_file() {
            return Some((dir.as_path(), direct));
        }
        let tree = dir.join("kernel");
        find_file(&tree, file).map(|path| (dir.as_path(), path))
    })
}

/// Resolve the whole list before loading it so a missing file cannot
/// leave the first half of a WLAN driver running.
fn plan(dirs: &[PathBuf], names: &[String]) -> Result<Vec<PathBuf>> {
    let mut indices = BTreeMap::<PathBuf, ModuleGraph>::new();
    let mut files = BTreeMap::new();
    let mut edges = BTreeMap::<String, Vec<String>>::new();
    let mut pending = Vec::new();
    let mut roots = Vec::new();
    for name in names {
        let file = format!("{name}.ko");
        let (dir, requested) = locate(dirs, &file).ok_or_else(|| anyhow!("{file} is in none of {dirs:?}"))?;
        files.insert(file.clone(), requested);
        roots.push(file.clone());
        pending.push((file, dir.to_owned()));
    }
    // A vendor index may describe a dependency stored in another tree.
    // Follow both its local edges and those of the selected file's own
    // index. Finish discovery before ordering: two roots can add edges
    // for the same file. A loose dependency without an index is a leaf.
    let mut visited = BTreeSet::new();
    while let Some((file, dir)) = pending.pop() {
        if !visited.insert((file.clone(), dir.clone())) {
            continue;
        }
        let graph = match indices.entry(dir.clone()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(parse_dep(&dir)?),
        };
        for dep in graph.deps.get(&file).into_iter().flatten() {
            let (owner, path) = dirs.iter().find_map(|d| find_in(d, dep).map(|p| (d, p)))
                .ok_or_else(|| anyhow!("{dep} is listed in {}/modules.dep but is in none of {dirs:?}", dir.display()))?;
            files.entry(dep.clone()).or_insert(path);
            let deps = edges.entry(file.clone()).or_default();
            if !deps.contains(dep) {
                deps.push(dep.clone());
            }
            if owner != &dir && graph.deps.contains_key(dep) {
                pending.push((dep.clone(), dir.clone()));
            }
            if owner == &dir || owner.join("modules.dep").try_exists()? {
                pending.push((dep.clone(), owner.clone()));
            }
        }
    }

    fn visit(
        file: &str,
        edges: &BTreeMap<String, Vec<String>>,
        visiting: &mut BTreeSet<String>,
        done: &mut BTreeSet<String>,
        order: &mut Vec<String>,
    ) -> Result<()> {
        if done.contains(file) {
            return Ok(());
        }
        if !visiting.insert(file.to_owned()) {
            bail!("circular module dependency at {file}");
        }
        for dep in edges.get(file).into_iter().flatten() {
            visit(dep, edges, visiting, done, order)?;
        }
        visiting.remove(file);
        done.insert(file.to_owned());
        order.push(file.to_owned());
        Ok(())
    }

    let (mut visiting, mut done, mut order) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for file in roots {
        visit(&file, &edges, &mut visiting, &mut done, &mut order)?;
    }
    Ok(order.iter().map(|name| files[name].clone()).collect())
}

/// Load the requested modules with their dependencies, dependencies first.
pub fn load(dirs: &[PathBuf], names: &[String]) -> Result<Vec<PathBuf>> {
    let paths = plan(dirs, names)?;
    for path in &paths {
        insmod(path, "")?;
    }
    Ok(paths)
}

/// A `modules.dep` graph: each module file mapped to the module files it
/// depends on. Keys and values are reduced to bare file names so the graph is
/// independent of where the modules were sourced from (GKI devices keep them
/// in several places: vendor_boot ramdisk, vendor_dlkm, vendor).
#[derive(Debug, Default)]
pub struct ModuleGraph {
    pub base: PathBuf,
    pub deps: BTreeMap<String, Vec<String>>,
}

pub fn parse_dep(base: impl AsRef<Path>) -> Result<ModuleGraph> {
    let base = base.as_ref().to_path_buf();
    let dep_path = base.join("modules.dep");
    let text = fs::read_to_string(&dep_path)
        .with_context(|| format!("read {}", dep_path.display()))?;
    let mut deps = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        let name = basename(lhs.trim());
        let ds = rhs.split_whitespace().map(basename).collect();
        deps.insert(name, ds);
    }
    Ok(ModuleGraph { base, deps })
}

fn basename(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string())
}

impl ModuleGraph {
    /// Topologically ordered load list. With an empty `requested`, every module
    /// in the graph is scheduled; otherwise only the requested modules and
    /// their transitive dependencies, dependencies first.
    pub fn load_order(&self, requested: &[String]) -> Vec<String> {
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        let list: Vec<String> = if requested.is_empty() {
            self.deps.keys().cloned().collect()
        } else {
            requested.to_vec()
        };
        for m in list {
            self.visit(&m, &mut seen, &mut order);
        }
        order
    }

    fn visit(&self, m: &str, seen: &mut BTreeSet<String>, order: &mut Vec<String>) {
        if !seen.insert(m.to_string()) {
            return;
        }
        if let Some(ds) = self.deps.get(m) {
            for d in ds {
                self.visit(d, seen, order);
            }
        }
        order.push(m.to_string());
    }

    pub fn resolve_path(&self, module: &str) -> Option<PathBuf> {
        let direct = self.base.join(module);
        if direct.exists() {
            return Some(direct);
        }
        find_file(&self.base, module)
    }
}

/// The file `name` in `dir`, or under it.
fn find_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    find_file(dir, name)
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        // Never follow a directory symlink or cross into another release's index.
        if e.file_type().is_ok_and(|kind| kind.is_dir()) {
            if !p.join("modules.dep").is_file() && let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if e.file_name() == name && p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Hand the open module `file` to the kernel with the settings `params`.
#[cfg(target_os = "android")]
fn finit_module(file: &fs::File, params: &str) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let params = std::ffi::CString::new(params).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let rc = unsafe { libc::syscall(libc::SYS_finit_module, file.as_raw_fd(), params.as_ptr(), 0 as libc::c_int) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn finit_module(_file: &fs::File, _params: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "modules are loaded only on the phone"))
}

pub fn insmod(path: impl AsRef<Path>, params: &str) -> Result<()> {
    let path = path.as_ref();
    let f = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    match finit_module(&f, params) {
        Ok(()) => Ok(()),
        // Already loaded is success for our purposes.
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("finit_module {}", path.display())),
    }
}

/// Take `names` out of the kernel, last loaded first. A module the kernel
/// does not have is not an error.
pub fn unload(names: &[String]) -> Result<Vec<String>> {
    let mut gone = Vec::new();
    for name in names.iter().rev() {
        if removed(name)? {
            gone.push(name.clone());
        }
    }
    Ok(gone)
}

#[cfg(target_os = "android")]
fn removed(name: &str) -> Result<bool> {
    let cname = std::ffi::CString::new(name).map_err(|e| anyhow!("{name} is no module's name: {e}"))?;
    let rc = unsafe { libc::syscall(libc::SYS_delete_module, cname.as_ptr(), libc::O_NONBLOCK as libc::c_int) };
    if rc == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::ENOENT) {
        return Ok(false);
    }
    Err(anyhow!("{name} is still in the kernel: {e}"))
}

#[cfg(not(target_os = "android"))]
fn removed(_name: &str) -> Result<bool> {
    bail!("modules are loaded only on the phone")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_dependencies_first() {
        let mut deps = BTreeMap::new();
        deps.insert("a.ko".to_string(), vec!["b.ko".to_string()]);
        deps.insert("b.ko".to_string(), vec!["c.ko".to_string()]);
        deps.insert("c.ko".to_string(), vec![]);
        let g = ModuleGraph { base: PathBuf::new(), deps };
        let order = g.load_order(&["a.ko".to_string()]);
        assert_eq!(order, vec!["c.ko", "b.ko", "a.ko"]);
    }

    #[test]
    fn wlan_uses_the_running_gki_index_and_flat_vendor_dependencies() {
        for release in ["6.1.157-android14-11-g14047afecd8b-ab16012876", "6.12.69-android16-6-g0a1dc0413ec7-ab16271006-4k"] {
            let tmp = tempfile::tempdir().unwrap();
            let vendor = tmp.path().join("vendor");
            let system = tmp.path().join("system");
            let base = system.join("lib/modules");
            fs::create_dir(&vendor).unwrap();
            for tree in [base.join(release), base.join("another-release")] {
                fs::create_dir_all(tree.join("kernel/net/rfkill")).unwrap();
                fs::write(tree.join("kernel/net/rfkill/rfkill.ko"), []).unwrap();
                fs::write(tree.join("modules.dep"), "kernel/net/rfkill/rfkill.ko:\n").unwrap();
            }
            for file in ["wifi.ko", "cfg80211.ko"] {
                fs::write(vendor.join(file), []).unwrap();
            }
            fs::write(vendor.join("modules.dep"), "wifi.ko: cfg80211.ko\ncfg80211.ko:\n").unwrap();
            let dirs = [vendor.clone(), system_tree(&system, release)];
            let rfkill = base.join(release).join("kernel/net/rfkill/rfkill.ko");
            assert_eq!(plan(&dirs, &["rfkill".into(), "wifi".into()]).unwrap(), [rfkill.clone(), vendor.join("cfg80211.ko"), vendor.join("wifi.ko")]);
            fs::write(vendor.join("modules.dep"), "wifi.ko: kernel/net/rfkill/rfkill.ko\n").unwrap();
            assert_eq!(plan(&dirs, &["wifi".into()]).unwrap(), [rfkill, vendor.join("wifi.ko")]);
            let wrong = [vendor, system_tree(&system, "missing-release")];
            assert!(plan(&wrong, &["rfkill".into()]).is_err());
            assert!(plan(&wrong, &["wifi".into()]).is_err());
        }
    }

    #[test]
    fn cross_source_planning_uses_the_winning_index_and_detects_cycles_before_loading() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = ["vendor", "system", "last"].map(|d| tmp.path().join(d));
        let [v, s, last] = &dirs;
        for dir in &dirs {
            fs::create_dir(dir).unwrap();
        }
        for path in [v.join("radio.ko"), s.join("controller.ko"), s.join("base.ko"), last.join("controller.ko")] {
            fs::write(path, []).unwrap();
        }
        fs::write(v.join("modules.dep"), "radio.ko: controller.ko\n").unwrap();
        fs::write(s.join("modules.dep"), "controller.ko: base.ko\nbase.ko:\n").unwrap();
        fs::write(last.join("modules.dep"), "controller.ko: wrong.ko\n").unwrap();
        let names = ["radio".into(), "controller".into(), "radio".into()];
        assert_eq!(plan(&dirs, &names).unwrap(), [s.join("base.ko"), s.join("controller.ko"), v.join("radio.ko")]);
        fs::write(s.join("modules.dep"), "controller.ko: radio.ko\n").unwrap();
        assert!(plan(&dirs, &names).unwrap_err().to_string().contains("circular"));
        fs::write(s.join("modules.dep"), "controller.ko: missing.ko\n").unwrap();
        assert!(plan(&dirs, &names).unwrap_err().to_string().contains("missing.ko"));
    }

    #[test]
    fn loose_dependency_can_have_further_edges_in_the_referring_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = ["vendor", "other"].map(|d| tmp.path().join(d));
        for dir in &dirs {
            fs::create_dir(dir).unwrap();
        }
        let paths = [dirs[0].join("base.ko"), dirs[1].join("aux.ko"), dirs[0].join("radio.ko")];
        for path in &paths {
            fs::write(path, []).unwrap();
        }
        fs::write(dirs[0].join("modules.dep"), "radio.ko: aux.ko\naux.ko: base.ko\n").unwrap();
        assert_eq!(plan(&dirs, &["radio".into()]).unwrap(), paths);
    }

    #[test]
    fn flat_system_modules_still_use_their_own_index() {
        for location in ["lib/modules", "flatten/lib/modules"] {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path().join(location);
            fs::create_dir_all(&base).unwrap();
            fs::write(base.join("modules.dep"), "rfkill.ko:\n").unwrap();
            let file = base.join("rfkill.ko");
            fs::write(&file, []).unwrap();
            assert_eq!(plan(&[system_tree(tmp.path(), "6.1")], &["rfkill".into()]).unwrap(), [file]);
        }
    }

    #[test]
    fn strips_paths_to_basenames() {
        assert_eq!(basename("kernel/drivers/foo/bar.ko"), "bar.ko");
    }
}
