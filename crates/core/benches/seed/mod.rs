//! Shared by the `budgets` bench and the `bench_seed` example: builds the same fixed-seed
//! long thread, so the data-path bench and the native window bench measure the same thread.

use hearth_core::store::{NewEvent, Store, TurnRole};
use hearth_protocol::{
    AgentEvent, AgentSessionId, StopReason, ThreadId, ToolKind, ToolStatus, UserInput,
};

/// A fixed-seed generator so every run builds the same thread.
pub struct Lcg(pub u64);
impl Lcg {
    pub fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// Appends `pairs` user/assistant turn pairs (so `2 * pairs` turns) to the thread.
pub fn add_turns(
    store: &mut Store,
    thread: &ThreadId,
    session: &AgentSessionId,
    pairs: usize,
    rng: &mut Lcg,
) {
    for i in 0..pairs {
        let user = store
            .start_turn(thread, session, TurnRole::User, None)
            .unwrap();
        store
            .set_turn_input(
                &user.id,
                &UserInput::Text {
                    text: format!("request number {i}"),
                },
            )
            .unwrap();
        let turn = store
            .start_turn(thread, session, TurnRole::Assistant, None)
            .unwrap();
        let mut events = vec![NewEvent {
            event: AgentEvent::ReasoningDelta {
                text: "thinking about the request".into(),
            },
            raw: None,
        }];
        for chunk in 0..(3 + rng.next(5)) {
            let text = format!(
                "chunk {chunk} {}",
                "word ".repeat(20 + rng.next(60) as usize)
            );
            events.push(NewEvent {
                event: AgentEvent::TextDelta { text },
                raw: None,
            });
        }
        let call = format!("call-{i}");
        events.push(NewEvent {
            event: AgentEvent::ToolStart {
                tool_call_id: call.clone(),
                tool: "read".into(),
                tool_kind: ToolKind::Read,
                title: "Read a file".into(),
            },
            raw: None,
        });
        events.push(NewEvent {
            event: AgentEvent::ToolOutput {
                tool_call_id: call.clone(),
                text: "line\n".repeat(30),
            },
            raw: None,
        });
        events.push(NewEvent {
            event: AgentEvent::ToolEnd {
                tool_call_id: call,
                status: ToolStatus::Completed,
            },
            raw: None,
        });
        events.push(NewEvent {
            event: AgentEvent::TurnEnd {
                stop_reason: StopReason::EndTurn,
            },
            raw: None,
        });
        store.append_events(&turn.id, &events).unwrap();
    }
}
