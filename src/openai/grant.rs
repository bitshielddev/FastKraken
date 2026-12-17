use super::{
    trouble::{Trouble, code},
    wire::unusable,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

pub(crate) const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub(crate) const PLAN: &str = "chatgpt.tokens.use.direct";
const LONGEST: usize = 64 * 1024;
const EARLY: u64 = 120;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Grant {
    pub(super) access: String,
    pub(super) refresh: String,
    pub(super) until: u64,
    pub(super) scopes: Vec<String>,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant").field("until", &self.until).field("scopes", &self.scopes).finish_non_exhaustive()
    }
}

fn token(body: &Value, name: &str) -> Option<String> {
    let token = body[name].as_str()?;
    let whole = !token.is_empty() && token.len() <= LONGEST && token.bytes().all(|byte| byte.is_ascii_graphic());
    whole.then(|| token.to_owned())
}

impl Grant {
    pub(super) fn read(body: &Value, before: Option<&Self>, now: u64) -> Result<Self, Trouble> {
        if !body["token_type"].as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("bearer")) {
            return Err(unusable("It did not hold a bearer token.", body));
        }
        let access = token(body, "access_token").ok_or_else(|| unusable("It held no access token.", body))?;
        let refresh = token(body, "refresh_token").or_else(|| before.map(|before| before.refresh.clone()));
        let refresh = refresh.ok_or_else(|| unusable("It held no refresh token, so the sign-in would end within the hour.", body))?;
        let lasts = body["expires_in"].as_u64().filter(|seconds| *seconds > 0).ok_or_else(|| unusable("It did not say how long the sign-in lasts.", body))?;
        let scopes = match (body["scope"].as_str(), before) {
            (Some(scope), _) => scope.split_ascii_whitespace().map(str::to_owned).collect(),
            (None, Some(before)) => before.scopes.clone(),
            (None, None) => Vec::new(),
        };
        Ok(Self { access, refresh, until: now.saturating_add(lasts), scopes })
    }

    pub(super) fn plan(&self) -> bool {
        self.scopes.iter().any(|scope| scope == PLAN)
    }

    pub(super) fn allowed(&self) -> String {
        let names: Vec<String> = self.scopes.iter().filter_map(|scope| code(scope)).take(12).collect();
        if names.is_empty() { format!("OpenAI's answer named no permissions. FastKraken needs {PLAN}.") } else { format!("OpenAI allowed only: {}. FastKraken needs {PLAN}.", names.join(", ")) }
    }

    pub(super) fn stale(&self, now: u64) -> bool {
        self.until <= now.saturating_add(EARLY)
    }
}
