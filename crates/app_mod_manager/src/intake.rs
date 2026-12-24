//! File-open/drop intake selects a package for review; it never installs it.

use std::path::{Path, PathBuf};

use mod_manager::controller::validate_intake;
use mod_manager::error::{Error, Result};

use crate::ctx::Ctx;
use crate::nav::{Dialog, NavRequest, Page};

pub fn accept(cx: &mut Ctx<'_>, path: &Path) -> Result<()> {
    let selected = validate_intake(path)?;
    if cx.shared.incoming_package.is_some() {
        return Err(Error::invalid("A package is already pending. Review or discard it before opening another."));
    }
    cx.shared.incoming_package = Some(selected);
    let has_profile = !cx.ctl.state.profile_id.is_empty();
    cx.ctl.state.status = if has_profile {
        "Package selected for review; waiting for current work to finish."
    } else {
        "Package selected for review. Create or open a local profile to continue."
    }
    .into();
    cx.nav.request = Some(if has_profile { NavRequest::Dialog(Dialog::Install) } else { NavRequest::Page(Page::Library) });
    Ok(())
}

/// Takes the pending package once the manager is idle with a library and a profile; the caller
/// prepares it for review.
pub fn poll(cx: &mut Ctx<'_>) -> Option<PathBuf> {
    let ctl = &cx.ctl;
    if ctl.busy() || ctl.runtime_active() || ctl.library.is_none() || ctl.state.profile_id.is_empty() {
        return None;
    }
    cx.shared.incoming_package.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use crate::nav::Nav;
    use crate::prefs::Prefs;
    use crate::shared::Shared;
    use crate::shortcuts::Shortcuts;
    use mod_manager::controller::Controller;

    struct Parts {
        nav: Nav,
        shared: Shared,
        prefs: Prefs,
        keys: Shortcuts,
    }

    impl Parts {
        fn new() -> Self {
            Self { nav: Nav::default(), shared: Shared::default(), prefs: Prefs::default(), keys: Shortcuts::default() }
        }

        fn cx<'a>(&'a mut self, ctl: &'a mut Controller) -> Ctx<'a> {
            Ctx { ctl, nav: &mut self.nav, shared: &mut self.shared, prefs: &mut self.prefs, keys: &self.keys }
        }
    }

    #[test]
    fn startup_archives_of_every_kind_are_held_without_a_library() {
        for extension in ["zip", "7z", "rar", "fomod"] {
            let mut f = fixtures::empty();
            let path = f.root().join(format!("generated.{extension}"));
            std::fs::write(&path, b"inert routing fixture").unwrap();
            let mut parts = Parts::new();
            accept(&mut parts.cx(&mut f.controller), &path).unwrap();
            assert_eq!(parts.shared.incoming_package.as_deref(), Some(std::path::absolute(&path).unwrap().as_path()));
            assert_eq!(parts.nav.request, Some(NavRequest::Page(Page::Library)));
            assert_eq!(
                f.controller.state.status,
                "Package selected for review. Create or open a local profile to continue."
            );
            assert!(f.controller.library.is_none() && !f.controller.busy());
            assert_eq!(poll(&mut parts.cx(&mut f.controller)), None);
        }
    }

    #[test]
    fn pending_package_waits_for_a_profile_then_is_taken_once() {
        let mut empty = fixtures::empty();
        let mut parts = Parts::new();
        let package = empty.package.clone();
        accept(&mut parts.cx(&mut empty.controller), &package).unwrap();
        assert_eq!(poll(&mut parts.cx(&mut empty.controller)), None);
        assert!(parts.shared.incoming_package.is_some());

        let mut seeded = fixtures::seeded();
        assert_eq!(poll(&mut parts.cx(&mut seeded.controller)), Some(std::path::absolute(&package).unwrap()));
        assert_eq!(parts.shared.incoming_package, None);
        assert_eq!(poll(&mut parts.cx(&mut seeded.controller)), None);
    }

    #[test]
    fn second_and_invalid_packages_preserve_the_pending_one() {
        let mut f = fixtures::seeded();
        let mut parts = Parts::new();
        let package = f.package.clone();
        accept(&mut parts.cx(&mut f.controller), &package).unwrap();
        assert_eq!(parts.nav.request, Some(NavRequest::Dialog(Dialog::Install)));
        let selected = parts.shared.incoming_package.clone();
        let text = fixtures::message(accept(&mut parts.cx(&mut f.controller), &package));
        assert_eq!(text, "A package is already pending. Review or discard it before opening another.");
        let absent = f.root().join("absent.zip");
        assert!(accept(&mut parts.cx(&mut f.controller), &absent).is_err());
        let wrong = f.root().join("file.exe");
        std::fs::write(&wrong, b"not an archive").unwrap();
        assert!(validate_intake(&wrong).is_err());
        assert_eq!(parts.shared.incoming_package, selected);
        assert!(!f.controller.busy());
    }
}
