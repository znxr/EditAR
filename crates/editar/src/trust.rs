use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, RwLock},
};

use serde_json::json;

use crate::{language::lsp::strings, os, settings};

pub const BLOCKED: &str = "This project is not trusted yet";

static TRUSTED: LazyLock<RwLock<Vec<PathBuf>>> = LazyLock::new(|| {
    let state = settings::state();
    let known = strings(&state["trusted"]).unwrap_or_else(|| {
        let old = strings(&state["recents"]).unwrap_or_default();
        old.into_iter()
            .filter(|path| Path::new(path) != os::home())
            .collect()
    });
    RwLock::new(known.into_iter().map(PathBuf::from).collect())
});

fn within(trusted: &[PathBuf], path: &Path) -> bool {
    trusted.iter().any(|root| path.starts_with(root))
}

pub fn allows(path: &Path) -> bool {
    cfg!(test)
        || path == os::home()
        || path.starts_with(crate::workspace::crew::place())
        || TRUSTED.read().is_ok_and(|trusted| within(&trusted, path))
}

pub fn allows_git(path: &Path) -> bool {
    allows(path)
        || TRUSTED
            .read()
            .is_ok_and(|trusted| trusted.iter().any(|root| root.starts_with(path)))
}

pub fn add(roots: &[PathBuf]) {
    let Ok(mut trusted) = TRUSTED.write() else {
        return;
    };
    for root in roots {
        if !within(&trusted, root) {
            trusted.push(root.clone());
        }
    }
    settings::update_state(|state| state["trusted"] = json!(*trusted));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_covers_what_is_inside_and_nothing_else() {
        let trusted = [PathBuf::from("/work/shop")];
        assert!(within(&trusted, Path::new("/work/shop/src")));
        assert!(!within(&trusted, Path::new("/work/shop-copy")));
        assert!(!within(&trusted, Path::new("/work")));
    }
}
