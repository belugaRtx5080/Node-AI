//! Portable dataset: normalized events, machine identity, and storage.

pub mod backup;
pub mod machine;
pub mod model;
pub mod store;

pub use backup::BackupDirs;
pub use machine::machine_id;
pub use model::{SOURCE_AGENT_LOGS, SOURCE_AGENT_SESSIONS, SOURCE_AGENT_STORE, SOURCE_WEB_CHAT};
pub use store::Store;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metrics::TokenCounts;
    use crate::core::time_window::TimeWindow;
    use crate::dataset::model::{Event, MessageRecord};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempData {
        path: PathBuf,
    }

    impl TempData {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "nodeai-test-{label}-{}-{stamp}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp data dir");
            Self { path }
        }
    }

    impl Drop for TempData {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn message(native: &str, ts_ms: i64, tokens: TokenCounts) -> Event {
        Event::Message(MessageRecord::new(
            "m-test",
            SOURCE_AGENT_STORE,
            native,
            "session-1",
            "/work/project",
            "assistant",
            "mystery-model",
            "acme",
            ts_ms,
            &tokens,
        ))
    }

    #[test]
    fn deduplicates_and_upserts_streamed_tokens() {
        let data = TempData::new("dedup");
        let now = 1_700_000_000_000i64;
        let partial = TokenCounts {
            input: 10,
            ..TokenCounts::default()
        };
        let final_counts = TokenCounts {
            input: 10,
            output: 250,
            cache_read: 1_000,
            cache_write: 20,
            reasoning: 40,
        };

        let mut store = Store::open(&data.path, "m-test".to_string()).unwrap();
        store.ingest(vec![message("msg-1", now, partial)]);
        store.ingest(vec![message("msg-1", now, partial)]);
        assert_eq!(store.stored_messages(), 1);

        store.ingest(vec![message("msg-1", now, final_counts)]);
        assert_eq!(store.stored_messages(), 1);
        let summary = store.summary(TimeWindow::AllTime, now);
        assert_eq!(summary.totals.messages, 1);
        assert_eq!(summary.totals.tokens.input, 10);
        assert_eq!(summary.totals.tokens.output, 250);
        assert_eq!(summary.totals.tokens.cache_read, 1_000);
        assert_eq!(summary.totals.tokens.cache_write, 20);
        assert_eq!(summary.totals.tokens.reasoning, 40);
        assert_eq!(summary.totals.sessions, 1);
        assert!(summary.cost.api_micros > 0);
        drop(store);

        // Reopening must not duplicate the message and must retain updates.
        let mut reopened = Store::open(&data.path, "m-test".to_string()).unwrap();
        assert_eq!(reopened.stored_messages(), 1);
        let summary = reopened.summary(TimeWindow::AllTime, now);
        assert_eq!(summary.totals.tokens.total(), 1_320);
    }

    #[test]
    fn windows_filter_exactly() {
        let data = TempData::new("windows");
        let now = 1_700_000_000_000i64;
        let mut store = Store::open(&data.path, "m-test".to_string()).unwrap();
        store.ingest(vec![
            message(
                "recent",
                now - 1_000,
                TokenCounts {
                    input: 100,
                    output: 100,
                    ..TokenCounts::default()
                },
            ),
            message(
                "two-days-old",
                now - 2 * 24 * 60 * 60 * 1000,
                TokenCounts {
                    input: 1_000,
                    output: 1_000,
                    ..TokenCounts::default()
                },
            ),
        ]);

        let day = store.summary(TimeWindow::Last24h, now).totals;
        assert_eq!(day.messages, 1);
        assert_eq!(day.tokens.total(), 200);

        let week = store.summary(TimeWindow::Last7d, now).totals;
        assert_eq!(week.messages, 2);
        assert_eq!(week.tokens.total(), 2_200);

        let all = store.summary(TimeWindow::AllTime, now).totals;
        assert_eq!(all.tokens.total(), 2_200);
    }

    #[test]
    fn harness_breakdown_groups_exact_tokens_and_sessions() {
        let data = TempData::new("harness");
        let now = 1_700_000_000_000i64;
        let mut store = Store::open(&data.path, "m-test".to_string()).unwrap();
        let opencode = Event::Message(
            MessageRecord::new(
                "m-test",
                SOURCE_AGENT_STORE,
                "opencode-1",
                "session-a",
                "/work/one",
                "assistant",
                "claude-sonnet-4-5",
                "anthropic",
                now,
                &TokenCounts {
                    input: 1_000,
                    output: 500,
                    ..TokenCounts::default()
                },
            )
            .with_harness("OpenCode"),
        );
        let claude = Event::Message(
            MessageRecord::new(
                "m-test",
                SOURCE_AGENT_SESSIONS,
                "claude-1",
                "session-b",
                "/work/two",
                "assistant",
                "gpt-5",
                "openai",
                now,
                &TokenCounts {
                    input: 2_000,
                    output: 250,
                    ..TokenCounts::default()
                },
            )
            .with_harness("Claude Code"),
        );
        store.ingest(vec![opencode, claude]);
        let summary = store.summary(TimeWindow::AllTime, now);
        assert_eq!(summary.by_harness.len(), 2);
        assert_eq!(summary.by_harness[0].key, "Claude Code");
        assert_eq!(summary.by_harness[0].totals.tokens.total(), 2_250);
        assert_eq!(summary.by_harness[0].totals.sessions, 1);
        assert_eq!(summary.by_harness[0].top_model, "gpt-5");
        assert!(summary.by_harness[0].cost.value_micros() > 0);
        assert_eq!(summary.by_harness[1].key, "OpenCode");
        assert_eq!(summary.by_harness[1].totals.tokens.total(), 1_500);
        // Lifetime per-harness counters power the SOURCES / HARNESSES status.
        assert_eq!(
            summary
                .all_time_harness_tokens
                .iter()
                .find(|(key, _)| key == "OpenCode")
                .map(|(_, tokens)| *tokens),
            Some(1_500)
        );
        assert_eq!(
            summary
                .all_time_harness_tokens
                .iter()
                .find(|(key, _)| key == "Claude Code")
                .map(|(_, tokens)| *tokens),
            Some(2_250)
        );
    }

    #[test]
    fn cache_hit_pricing_is_applied_to_spend() {
        let data = TempData::new("pricing");
        let now = 1_700_000_000_000i64;
        let mut store = Store::open(&data.path, "m-test".to_string()).unwrap();
        store.ingest(vec![Event::Message(MessageRecord::new(
            "m-test",
            SOURCE_AGENT_STORE,
            "billed",
            "session-2",
            "/work/project",
            "assistant",
            "mystery-model",
            "acme",
            now,
            &TokenCounts {
                input: 1_000_000,
                output: 0,
                cache_read: 1_000_000,
                cache_write: 0,
                reasoning: 0,
            },
        ))]);
        let summary = store.summary(TimeWindow::AllTime, now);
        // Smart fallback hosted rate for an unrecognized standard tier:
        // $0.30 input and $0.06 cache read per million.
        assert_eq!(summary.cost.api_micros, 360_000);
        assert_eq!(summary.cost.cache_saved_micros, 240_000);
    }
}
