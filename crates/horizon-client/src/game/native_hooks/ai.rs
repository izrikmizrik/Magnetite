//! `AiServerHost::ask_ai` and the `ai_answer` hook, Magnetite's experiment: a mod asks the server's AI
//! model, an NPC answers in its own words. The model and its quota are the supervisor's
//! (`horizon-server`, `[ai]` in `server.toml`): a question goes to its `POST /api/v1/ai/ask`, at the
//! address and with the token of `.horizon/api.json` in the server folder, on a thread of its own, and
//! the answer comes back at the start of a server tick. Single player has no supervisor: `Off`.
use super::*;
use mod_api::{AiError, AiRequestId, MAX_AI_QUESTION, MAX_AI_QUESTIONS};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{LazyLock, Mutex};

/// An answer back from a thread: the mod, the question's id, the text, whether it failed.
type Answer = (String, AiRequestId, String, bool);

struct Questions {
    next: u64,
    waiting: HashMap<String, usize>,
    send: Sender<Answer>,
    answers: Receiver<Answer>,
}

static QUESTIONS: LazyLock<Mutex<Questions>> = LazyLock::new(|| {
    let (send, answers) = channel();
    Mutex::new(Questions {
        next: 1,
        waiting: HashMap::new(),
        send,
        answers,
    })
});

/// The supervisor's control API, from the server folder (the game's working directory).
fn endpoint() -> Option<(String, String)> {
    let text = std::fs::read_to_string(".horizon/api.json").ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((
        v["address"].as_str()?.to_owned(),
        v["token"].as_str()?.to_owned(),
    ))
}

/// Asks the supervisor; its reply's `text`, or why there is none.
fn ask(
    address: &str,
    token: &str,
    owner: &str,
    question: &str,
    context: &str,
) -> Result<String, String> {
    let body = serde_json::json!({ "mod": owner, "question": question, "context": context });
    let reply = ureq::post(&format!("http://{address}/api/v1/ai/ask"))
        .set("authorization", &format!("Bearer {token}"))
        .set("x-horizon-actor", "mod")
        .timeout(std::time::Duration::from_secs(180))
        .send_string(&body.to_string());
    let text = match reply {
        Ok(r) => r.into_string().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(_, r)) => {
            let text = r.into_string().unwrap_or_default();
            let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            return Err(v["error"].as_str().map_or(text, str::to_owned));
        }
        Err(e) => return Err(e.to_string()),
    };
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    v["text"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "the server's model answered nothing".into())
}

/// Checks a question: its size, the owner's count of waiting ones, the model being there.
fn check(question: &str, context: &str, waiting: usize, server: bool) -> Result<(), AiError> {
    if question.trim().is_empty() || question.len() + context.len() > MAX_AI_QUESTION {
        return Err(AiError::TooLong);
    }
    if !server {
        return Err(AiError::Off);
    }
    if waiting >= MAX_AI_QUESTIONS {
        return Err(AiError::TooMany);
    }
    Ok(())
}

impl Game<'_> {
    pub(in crate::game) fn ask_ai(
        &mut self,
        question: &str,
        context: &str,
    ) -> Result<AiRequestId, AiError> {
        let Some(owner) = mod_api::content::crash::current_native_mod() else {
            return Err(AiError::NotInMod);
        };
        let found = if self.options.execution_role.is_client() {
            None
        } else {
            endpoint()
        };
        let mut questions = QUESTIONS.lock().unwrap();
        let waiting = questions.waiting.get(owner).copied().unwrap_or(0);
        check(question, context, waiting, found.is_some())?;
        let Some((address, token)) = found else {
            return Err(AiError::Off);
        };
        let id = AiRequestId(questions.next);
        questions.next += 1;
        *questions.waiting.entry(owner.to_owned()).or_default() += 1;
        let send = questions.send.clone();
        let key = owner.to_owned();
        let (owner, question, context) =
            (owner.to_owned(), question.to_owned(), context.to_owned());
        let spawned = std::thread::Builder::new()
            .name("mod AI question".into())
            .spawn(move || {
                let (text, failed) = match ask(&address, &token, &owner, &question, &context) {
                    Ok(text) => (text, false),
                    Err(why) => (why, true),
                };
                let _ = send.send((owner, id, text, failed));
            });
        if spawned.is_err() {
            if let Some(n) = questions.waiting.get_mut(&key) {
                *n = n.saturating_sub(1);
            }
            return Err(AiError::Off);
        }
        Ok(id)
    }

    /// At the start of a server tick: the answers that came, each to the mod that asked.
    pub(in crate::game) fn tick_ai_answers(&mut self) {
        let answers: Vec<Answer> = {
            let Ok(mut questions) = QUESTIONS.try_lock() else {
                return;
            };
            let answers: Vec<Answer> = questions.answers.try_iter().collect();
            for (owner, ..) in &answers {
                if let Some(n) = questions.waiting.get_mut(owner) {
                    *n = n.saturating_sub(1);
                }
            }
            answers
        };
        for (owner, id, text, failed) in answers {
            self.native_ai_answer(&owner, id, &text, failed);
        }
    }

    /// The answer to the question mod `mod_id` asked with `ask_ai`: `request` is the id `ask_ai`
    /// returned and `text` the model's words, or with `failed` why there are none.
    pub(in crate::game) fn native_ai_answer(
        &mut self,
        mod_id: &str,
        request: AiRequestId,
        text: &str,
        failed: bool,
    ) {
        self.fire_ai_answer(mod_id, request, text, failed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_checked_before_they_go() {
        assert_eq!(check("hi", "", 0, true), Ok(()));
        assert_eq!(check("  ", "", 0, true), Err(AiError::TooLong));
        assert_eq!(
            check("hi", &"x".repeat(MAX_AI_QUESTION), 0, true),
            Err(AiError::TooLong)
        );
        assert_eq!(check("hi", "", 0, false), Err(AiError::Off));
        assert_eq!(
            check("hi", "", MAX_AI_QUESTIONS, true),
            Err(AiError::TooMany)
        );
    }
}
