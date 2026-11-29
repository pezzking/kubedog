//! The Ai Agent's Channels tab: the list of channels, the form to add or change one, Try, and the look at the exact
//! message before the first save. Secrets typed here go straight to the keychain (`report::keep_secret`).
// Much of this is still empty and unused; take this out once it's all in use.
#![allow(dead_code)]

use super::work::said;
use super::*;

/// What the Channels tab keeps while Kubedog runs (owned by this file: add fields freely).
#[derive(Default)]
pub(super) struct ChanForm {
    /// The channel being added or changed, by id; None: just the list.
    pub(super) open: Option<String>,
}

impl KubedogApp {
    /// The Channels tab of the Ai Agent page.
    pub(super) fn channels_tab(&mut self, ui: &mut Ui) {
        said(ui, &format!("{} channels. Nothing is sent until a channel is added.", self.prefs.channels.len()), TEXT_SUBTLE());
    }

    /// For a picture (KUBEDOG_SHOT_CHANNELS=1, called every frame of a screenshot while it's set): made-up channels
    /// in `self.prefs.channels`, never saved, no keychain. Must do nothing when they're there already.
    pub(super) fn shot_channels(&mut self) {}
}
