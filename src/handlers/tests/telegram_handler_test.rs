use crate::domain::telegram::*;
use crate::engine::telegram_engine::MockTelegramExecutor;
use crate::engine::telegram_engine::{TelegramApp, TelegramExecutor};
use crate::handlers::telegram_handler::*;
use anyhow::anyhow;
use mockall::predicate::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

// The bot worker with the demo app, as the pack starts it.
async fn run_demo(api: MockTelegramExecutor, shutdown: CancellationToken) -> anyhow::Result<()> {
    run_telegram_bot(
        Arc::new(api),
        Arc::new(DemoTelegramApp),
        DEFAULT_MAX_CONCURRENT,
        shutdown,
    )
    .await
}

fn command_update(update_id: i64, text: &str) -> Update {
    Update {
        update_id,
        message: Some(IncomingMessage {
            message_id: 1,
            from: None,
            chat: Chat {
                id: 5,
                kind: "private".to_string(),
            },
            text: Some(text.to_string()),
        }),
        callback_query: None,
    }
}

fn button_tap(data: &str) -> Update {
    Update {
        update_id: 1,
        message: None,
        callback_query: Some(CallbackQuery {
            id: "tap-1".to_string(),
            from: None,
            data: Some(data.to_string()),
            message: Some(IncomingMessage {
                message_id: 43,
                from: None,
                chat: Chat {
                    id: 5,
                    kind: "private".to_string(),
                },
                text: Some("Pick one:".to_string()),
            }),
        }),
    }
}

fn bot_user() -> BotUser {
    BotUser {
        id: 1,
        username: Some("CardBot".to_string()),
    }
}

#[test]
fn test_command_name() {
    assert_eq!(command_name("/ping"), "/ping");
    assert_eq!(command_name("/ping@CardBot"), "/ping");
    assert_eq!(command_name("/choose now please"), "/choose");
    assert_eq!(command_name(""), "");
}

#[tokio::test]
async fn test_ping_replies_pong() {
    let mut api = MockTelegramExecutor::new();
    api.expect_send_message()
        .with(eq(5), eq("PONG!".to_string()), eq(None))
        .times(1)
        .returning(|_, _, _| Ok(()));

    handle_update(&api, command_update(1, "/ping"))
        .await
        .unwrap();
}

#[tokio::test]
async fn test_ping_with_bot_name_in_group() {
    let mut api = MockTelegramExecutor::new();
    api.expect_send_message()
        .with(eq(5), eq("PONG!".to_string()), eq(None))
        .times(1)
        .returning(|_, _, _| Ok(()));

    handle_update(&api, command_update(1, "/ping@CardBot"))
        .await
        .unwrap();
}

#[tokio::test]
async fn test_unknown_command() {
    let mut api = MockTelegramExecutor::new();
    api.expect_send_message()
        .with(
            eq(5),
            eq("Unknown command. Try /ping.".to_string()),
            eq(None),
        )
        .times(1)
        .returning(|_, _, _| Ok(()));

    handle_update(&api, command_update(1, "/foo"))
        .await
        .unwrap();
}

#[tokio::test]
async fn test_plain_text_is_ignored() {
    // No expectations: any call to the mock would fail the test.
    let api = MockTelegramExecutor::new();

    handle_update(&api, command_update(1, "hello bot"))
        .await
        .unwrap();
}

#[tokio::test]
async fn test_choose_sends_yes_no_buttons() {
    let expected_keyboard = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![
            InlineKeyboardButton {
                text: "Yes".to_string(),
                callback_data: "choose:yes".to_string(),
            },
            InlineKeyboardButton {
                text: "No".to_string(),
                callback_data: "choose:no".to_string(),
            },
        ]],
    };
    let mut api = MockTelegramExecutor::new();
    api.expect_send_message()
        .with(
            eq(5),
            eq("Pick one:".to_string()),
            eq(Some(expected_keyboard)),
        )
        .times(1)
        .returning(|_, _, _| Ok(()));

    handle_update(&api, command_update(1, "/choose"))
        .await
        .unwrap();
}

#[tokio::test]
async fn test_tap_yes_edits_message_and_stops_spinner() {
    let mut api = MockTelegramExecutor::new();
    api.expect_edit_message_text()
        .with(eq(5), eq(43), eq("You chose: Yes".to_string()), eq(None))
        .times(1)
        .returning(|_, _, _, _| Ok(()));
    api.expect_answer_callback_query()
        .with(eq("tap-1".to_string()))
        .times(1)
        .returning(|_| Ok(()));

    handle_update(&api, button_tap("choose:yes")).await.unwrap();
}

#[tokio::test]
async fn test_tap_still_answered_when_edit_fails() {
    let mut api = MockTelegramExecutor::new();
    api.expect_edit_message_text()
        .times(1)
        .returning(|_, _, _, _| Err(anyhow!("message is not modified")));
    api.expect_answer_callback_query()
        .times(1)
        .returning(|_| Ok(()));

    let result = handle_update(&api, button_tap("choose:no")).await;

    assert_eq!(result.unwrap_err().to_string(), "message is not modified");
}

#[tokio::test]
async fn test_unknown_button_only_stops_spinner() {
    let mut api = MockTelegramExecutor::new();
    api.expect_answer_callback_query()
        .times(1)
        .returning(|_| Ok(()));

    handle_update(&api, button_tap("something:else"))
        .await
        .unwrap();
}

#[tokio::test]
async fn test_bot_handles_update_then_confirms_it_on_shutdown() {
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let mut api = MockTelegramExecutor::new();

    api.expect_get_me().times(1).returning(|| Ok(bot_user()));
    // First poll: no offset yet, one /ping arrives.
    api.expect_get_updates()
        .with(eq(None), eq(POLL_TIMEOUT_SECS))
        .times(1)
        .returning(|_, _| Ok(vec![command_update(7, "/ping")]));
    api.expect_send_message()
        .with(eq(5), eq("PONG!".to_string()), eq(None))
        .times(1)
        .returning(|_, _, _| Ok(()));
    // Second poll asks for update 8 (confirming 7); meanwhile, Ctrl+C.
    api.expect_get_updates()
        .with(eq(Some(8)), eq(POLL_TIMEOUT_SECS))
        .times(1)
        .returning(move |_, _| {
            stop.cancel();
            Ok(vec![])
        });
    // Last call on the way out: confirm 7 without waiting.
    api.expect_get_updates()
        .with(eq(Some(8)), eq(0))
        .times(1)
        .returning(|_, _| Ok(vec![]));

    run_demo(api, shutdown).await.unwrap();
}

#[tokio::test]
async fn test_failing_update_is_skipped_not_retried() {
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let mut api = MockTelegramExecutor::new();

    api.expect_get_me().times(1).returning(|| Ok(bot_user()));
    api.expect_get_updates()
        .with(eq(None), eq(POLL_TIMEOUT_SECS))
        .times(1)
        .returning(|_, _| Ok(vec![command_update(7, "/ping")]));
    api.expect_send_message()
        .times(1)
        .returning(|_, _, _| Err(anyhow!("chat not found")));
    // Even though answering failed, the next poll moves on to update 8.
    api.expect_get_updates()
        .with(eq(Some(8)), always())
        .returning(move |_, _| {
            stop.cancel();
            Ok(vec![])
        });

    run_demo(api, shutdown).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn test_polling_error_is_retried() {
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let mut api = MockTelegramExecutor::new();
    let mut calls = 0;

    api.expect_get_me().times(1).returning(|| Ok(bot_user()));
    api.expect_get_updates().times(2).returning(move |_, _| {
        calls += 1;
        if calls == 1 {
            Err(anyhow!("connection reset"))
        } else {
            stop.cancel();
            Ok(vec![])
        }
    });

    // Returns Ok: a network error while polling doesn't kill the worker.
    run_demo(api, shutdown).await.unwrap();
}

#[tokio::test]
async fn test_wrong_token_fails_the_worker() {
    let mut api = MockTelegramExecutor::new();
    api.expect_get_me()
        .times(1)
        .returning(|| Err(anyhow!("telegram getMe failed: Unauthorized")));

    let result = run_demo(api, CancellationToken::new()).await;

    assert_eq!(
        result.unwrap_err().to_string(),
        "telegram getMe failed: Unauthorized"
    );
}

// ---------------------------------------------------------------------------------------
// EX0037: per-chat order, chats in parallel, batches confirmed only when handled
// ---------------------------------------------------------------------------------------

fn text_from(update_id: i64, chat_id: i64, text: &str) -> Update {
    Update {
        update_id,
        message: Some(IncomingMessage {
            message_id: update_id,
            from: Some(TelegramUser {
                id: chat_id,
                ..Default::default()
            }),
            chat: Chat {
                id: chat_id,
                kind: "private".to_string(),
            },
            text: Some(text.to_string()),
        }),
        callback_query: None,
    }
}

// Records "<chat>:<text>" when each update finishes. Texts starting with "slow" take 5 s.
struct RecordingApp {
    finished: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl TelegramApp for RecordingApp {
    async fn handle(&self, _api: Arc<dyn TelegramExecutor>, update: Update) -> anyhow::Result<()> {
        let message = update.message.unwrap();
        let text = message.text.unwrap();
        if text.starts_with("slow") {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        self.finished
            .lock()
            .unwrap()
            .push(format!("{}:{}", message.chat.id, text));
        Ok(())
    }
}

#[test]
fn test_group_by_chat_keeps_order_within_a_chat() {
    let groups = group_by_chat(vec![
        text_from(1, 10, "a"),
        text_from(2, 20, "b"),
        text_from(3, 10, "c"),
    ]);
    let ids: Vec<Vec<i64>> = groups
        .iter()
        .map(|g| g.iter().map(|u| u.update_id).collect())
        .collect();
    assert_eq!(ids, vec![vec![1, 3], vec![2]]);
}

#[tokio::test(start_paused = true)]
async fn test_a_slow_chat_does_not_delay_another_chat() {
    let app = Arc::new(RecordingApp {
        finished: Mutex::new(vec![]),
    });
    let api: Arc<dyn TelegramExecutor> = Arc::new(MockTelegramExecutor::new());
    let dyn_app: Arc<dyn TelegramApp> = app.clone();
    let batch = vec![
        text_from(1, 10, "slow one"),
        text_from(2, 10, "after slow"),
        text_from(3, 20, "quick"),
    ];

    let done = handle_batch(
        &api,
        &dyn_app,
        batch,
        DEFAULT_MAX_CONCURRENT,
        &CancellationToken::new(),
    )
    .await;

    assert!(done);
    // Chat 20 finished first; chat 10 kept its own order.
    assert_eq!(
        *app.finished.lock().unwrap(),
        vec!["20:quick", "10:slow one", "10:after slow"]
    );
}

#[tokio::test(start_paused = true)]
async fn test_shutdown_mid_batch_does_not_confirm_it() {
    let app = Arc::new(RecordingApp {
        finished: Mutex::new(vec![]),
    });
    let api: Arc<dyn TelegramExecutor> = Arc::new(MockTelegramExecutor::new());
    let dyn_app: Arc<dyn TelegramApp> = app.clone();
    let shutdown = CancellationToken::new();
    shutdown.cancel();

    // The slow update needs 5 s, shutdown allows 3: the batch is not reported as handled.
    let done = handle_batch(&api, &dyn_app, vec![text_from(1, 10, "slow")], 4, &shutdown).await;

    assert!(!done);
}

#[tokio::test]
async fn test_batch_of_two_is_confirmed_with_the_highest_id() {
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let mut api = MockTelegramExecutor::new();
    api.expect_get_me().times(1).returning(|| Ok(bot_user()));
    api.expect_get_updates()
        .with(eq(None), eq(POLL_TIMEOUT_SECS))
        .times(1)
        .returning(|_, _| Ok(vec![text_from(7, 5, "/ping"), text_from(9, 6, "/ping")]));
    api.expect_send_message()
        .times(2)
        .returning(|_, _, _| Ok(()));
    // Both handled: the next poll confirms everything up to 9.
    api.expect_get_updates()
        .with(eq(Some(10)), eq(POLL_TIMEOUT_SECS))
        .times(1)
        .returning(move |_, _| {
            stop.cancel();
            Ok(vec![])
        });
    api.expect_get_updates()
        .with(eq(Some(10)), eq(0))
        .times(1)
        .returning(|_, _| Ok(vec![]));

    run_demo(api, shutdown).await.unwrap();
}

#[test]
fn test_max_concurrent_from_env() {
    assert_eq!(max_concurrent_from(None), DEFAULT_MAX_CONCURRENT);
    assert_eq!(max_concurrent_from(Some("4".to_string())), 4);
}

#[test]
#[should_panic(expected = "TELEGRAM_MAX_CONCURRENT must be a number greater than 0.")]
fn test_max_concurrent_zero_panics() {
    max_concurrent_from(Some("0".to_string()));
}

// EX0044: an app with command menus gets them set when the bot starts, one call per
// language; a failure doesn't stop the bot.
struct MenuApp;

#[async_trait::async_trait]
impl TelegramApp for MenuApp {
    async fn handle(&self, _api: Arc<dyn TelegramExecutor>, _update: Update) -> anyhow::Result<()> {
        Ok(())
    }
    fn command_menus(&self) -> Vec<CommandMenu> {
        let menu = |language: Option<&str>, description: &str| CommandMenu {
            language_code: language.map(String::from),
            commands: vec![BotCommand {
                command: "wallet".into(),
                description: description.into(),
            }],
        };
        vec![menu(None, "Your coins"), menu(Some("pt"), "Suas moedas")]
    }
}

#[tokio::test]
async fn test_the_apps_command_menus_are_set_at_start() {
    let mut api = MockTelegramExecutor::new();
    api.expect_get_me().returning(|| {
        Ok(BotUser {
            id: 1,
            username: Some("CardBot".into()),
        })
    });
    api.expect_set_my_commands()
        .withf(|commands, language| language.is_none() && commands[0].description == "Your coins")
        .times(1)
        .returning(|_, _| Ok(()));
    api.expect_set_my_commands()
        .withf(|commands, language| {
            language.as_deref() == Some("pt") && commands[0].description == "Suas moedas"
        })
        .times(1)
        .returning(|_, _| Err(anyhow!("network down")));
    let shutdown = CancellationToken::new();
    shutdown.cancel();

    let result = run_telegram_bot(
        Arc::new(api),
        Arc::new(MenuApp),
        DEFAULT_MAX_CONCURRENT,
        shutdown,
    )
    .await;

    assert!(result.is_ok());
}
