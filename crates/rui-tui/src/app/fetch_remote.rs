use super::*;
use crossterm::event::{KeyCode, KeyEvent};

pub(crate) struct FetchRemotePopup {
    pub remotes: Vec<String>,
    pub index: usize,
    continuation: FetchRemoteContinuation,
}

pub(super) enum FetchRemoteContinuation {
    LaunchCheckout,
    BackgroundAgent(super::run_agent::AgentTarget),
}

impl FetchRemotePopup {
    pub(super) fn new(remotes: Vec<String>, continuation: FetchRemoteContinuation) -> Self {
        Self {
            remotes,
            index: 0,
            continuation,
        }
    }
}

impl App {
    pub(crate) fn fetch_remote_popup(&self) -> Option<&FetchRemotePopup> {
        self.fetch_remote_popup.as_ref()
    }

    pub(crate) fn fetch_remote_popup_labels(&self) -> Vec<String> {
        self.fetch_remote_popup
            .as_ref()
            .map_or_else(Vec::new, |popup| popup.remotes.clone())
    }

    pub(super) fn fetch_remote_or_open(
        &mut self,
        continuation: FetchRemoteContinuation,
    ) -> Option<String> {
        let remotes = local::remote_names(&self.local_repo.root).unwrap_or_default();
        match remotes.as_slice() {
            [remote] => Some(remote.clone()),
            [] => Some("origin".into()),
            _ => {
                self.fetch_remote_popup = Some(FetchRemotePopup::new(remotes, continuation));
                None
            }
        }
    }

    pub(super) fn handle_fetch_remote_key(&mut self, key: KeyEvent) -> bool {
        let Some(mut popup) = self.fetch_remote_popup.take() else {
            return false;
        };
        if let Some(index) = self.popup_list_target(key, popup.index, popup.remotes.len()) {
            popup.index = index;
            self.fetch_remote_popup = Some(popup);
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {}
            KeyCode::Enter => {
                if let Some(remote) = popup.remotes.get(popup.index).cloned() {
                    match popup.continuation {
                        FetchRemoteContinuation::LaunchCheckout => {
                            self.selected_fetch_remote = Some(remote);
                            self.pending_action = Some(PendingAction::LaunchCheckout);
                        }
                        FetchRemoteContinuation::BackgroundAgent(mut target) => {
                            target.fetch_remote = Some(remote);
                            self.pending_action =
                                Some(PendingAction::LaunchBackgroundAgent(target));
                        }
                    }
                }
            }
            _ => self.fetch_remote_popup = Some(popup),
        }
        true
    }
}
