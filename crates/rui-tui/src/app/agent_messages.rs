use super::*;
use crossterm::event::{KeyCode, KeyEvent};

const AGENT_MESSAGES_MAX: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentMessage {
    pub(crate) at: std::time::SystemTime,
    pub(crate) text: String,
}

impl App {
    pub(super) fn record_agent_message(&mut self, text: String) {
        if self.agent_messages.len() == AGENT_MESSAGES_MAX {
            self.agent_messages.remove(0);
        }
        self.agent_messages.push(AgentMessage {
            at: std::time::SystemTime::now(),
            text,
        });
        if self.agent_messages_open && self.agent_messages_scroll > 0 {
            self.scroll_agent_messages(1);
        }
    }

    pub(crate) fn agent_messages(&self) -> &[AgentMessage] {
        &self.agent_messages
    }

    pub(crate) fn agent_messages_open(&self) -> bool {
        self.agent_messages_open
    }

    pub(crate) fn agent_messages_scroll(&self) -> usize {
        self.agent_messages_scroll
    }

    pub(super) fn open_agent_messages(&mut self) {
        self.agent_messages_open = true;
        self.agent_messages_scroll = 0;
        self.clear_pending_prefix();
    }

    pub(super) fn handle_agent_messages_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('H') => {
                self.agent_messages_open = false;
            }
            KeyCode::Char('j') | KeyCode::Down => self.scroll_agent_messages(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_agent_messages(-1),
            KeyCode::Char('g') | KeyCode::Home => self.agent_messages_scroll = 0,
            _ => {}
        }
        true
    }

    pub(super) fn scroll_agent_messages(&mut self, delta: isize) {
        let max = self.agent_messages.len().saturating_sub(1);
        self.agent_messages_scroll = self
            .agent_messages_scroll
            .saturating_add_signed(delta)
            .min(max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn agent_messages_keep_the_latest_fifty() {
        let mut app = app();
        for index in 0..=AGENT_MESSAGES_MAX {
            app.record_agent_message(format!("m{index}"));
        }

        let texts: Vec<_> = app
            .agent_messages()
            .iter()
            .map(|m| m.text.as_str())
            .collect();
        assert_eq!(texts.len(), AGENT_MESSAGES_MAX);
        assert_eq!(texts.first(), Some(&"m1"));
        assert_eq!(texts.last(), Some(&"m50"));
    }

    #[test]
    fn agent_messages_open_with_h_and_bh_on_both_screens_and_close_with_q() {
        let mut app = app();
        for screen in [Screen::List, Screen::Review(0)] {
            app.screen = screen;
            press(&mut app, KeyCode::Char('H'));
            assert_eq!(app.active_overlay(), Some(OverlayState::AgentMessages));

            press(&mut app, KeyCode::Char('q'));
            assert!(!app.agent_messages_open());
            assert!(app.running);

            press(&mut app, KeyCode::Char('b'));
            press(&mut app, KeyCode::Char('h'));
            assert_eq!(app.active_overlay(), Some(OverlayState::AgentMessages));

            press(&mut app, KeyCode::Char('q'));
            assert!(!app.agent_messages_open());
        }
    }

    #[test]
    fn agent_messages_scroll_stays_within_the_messages() {
        let mut app = app();
        app.record_agent_message("a".into());
        app.record_agent_message("b".into());
        press(&mut app, KeyCode::Char('H'));

        for _ in 0..5 {
            press(&mut app, KeyCode::Char('j'));
        }
        assert_eq!(app.agent_messages_scroll(), 1);
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.agent_messages_scroll(), 0);
    }

    #[test]
    fn h_does_nothing_in_local_mode_where_no_agent_connects() {
        let mut app = app();
        app.local_mode = true;

        press(&mut app, KeyCode::Char('H'));

        assert!(!app.agent_messages_open());
    }

    #[test]
    fn a_new_message_keeps_the_scrolled_message_in_view() {
        let mut app = app();
        for text in ["a", "b", "c"] {
            app.record_agent_message(text.into());
        }
        press(&mut app, KeyCode::Char('H'));
        press(&mut app, KeyCode::Char('j'));

        app.record_agent_message("d".into());

        let shown = app
            .agent_messages()
            .iter()
            .rev()
            .nth(app.agent_messages_scroll());
        assert_eq!(shown.map(|m| m.text.as_str()), Some("b"));
    }

    #[test]
    fn agent_messages_close_while_a_blocking_operation_runs() {
        let mut app = app();
        press(&mut app, KeyCode::Char('H'));
        app.local_checkout_operation = Some(ActiveOperation::LoadingWorktreeDiff);
        assert!(app.blocking_operation().is_some());

        press(&mut app, KeyCode::Char('q'));

        assert!(!app.agent_messages_open());
    }

    #[test]
    fn agent_messages_take_keys_before_an_error_popup_below() {
        let mut app = app();
        press(&mut app, KeyCode::Char('H'));
        app.error_message = Some("boom".into());

        press(&mut app, KeyCode::Char('q'));

        assert!(!app.agent_messages_open());
        assert!(app.error_message.is_some());
    }

    #[test]
    fn question_mark_does_not_open_help_over_agent_messages() {
        let mut app = app();
        press(&mut app, KeyCode::Char('H'));

        press(&mut app, KeyCode::Char('?'));

        assert!(!app.help_open);
        assert!(app.agent_messages_open());
    }

    #[test]
    fn agent_messages_overlay_swallows_keys_meant_for_the_screen_below() {
        let mut app = app();
        let selected = app.selected_index;
        press(&mut app, KeyCode::Char('H'));
        press(&mut app, KeyCode::Char('r'));
        assert!(app.agent_messages_open());
        assert_eq!(app.selected_index, selected);
    }
}
