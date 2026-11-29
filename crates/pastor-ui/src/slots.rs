//! Shared type aliases for the late-bound callback slots used across views.
//!
//! Most view builders create widgets first and wire their behaviour later,
//! so they hold the real handler in an `Rc<RefCell<Option<Rc<dyn Fn(_)>>>>`
//! slot that is filled in once the surrounding view is known. Centralising
//! the slot types keeps signatures readable.

use std::cell::RefCell;
use std::rc::Rc;

use crate::views::CircularProgress;
use pastor_core::{Package, PackageState};

/// Slot holding a parameterless refresh/reload closure.
pub type RefreshSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// Slot holding a closure that loads a view from a file path.
pub type PathBufSlot = Rc<RefCell<Option<Rc<dyn Fn(std::path::PathBuf)>>>>;

/// Slot holding a closure that installs a package list in place.
pub type PackageVecSlot = Rc<RefCell<Option<Rc<dyn Fn(Vec<Package>)>>>>;

/// Slot holding the "open package" style closure.
pub type PackageSlot = Rc<RefCell<Option<Rc<dyn Fn(Package)>>>>;

/// Slot holding a closure reacting to a package state change.
pub type PackageStateSlot = Rc<RefCell<Option<Rc<dyn Fn(PackageState)>>>>;

/// Closure that swaps the main content view to `name`, optionally providing
/// the widget to show (e.g. a freshly built details page).
pub type NavigateFn = Rc<dyn Fn(&str, Option<gtk4::Widget>)>;

/// Live progress widgets for the current action: (spinner, status label).
pub type ProgressWidgets = (CircularProgress, gtk4::Label);
