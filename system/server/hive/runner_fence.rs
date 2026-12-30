//! External-agent identity, runner epoch fencing, turn evidence and tracker/policy error classifiers.
use super::*;

impl Hive {
    pub(crate) fn infer_external_provider(agent: &str) -> String {
        match agent.trim().to_ascii_lowercase().split_once(':').map(|(p, _)| p).unwrap_or("") {
            "antigravity" | "agy" => "antigravity".into(),
            "codex" => "codex".into(),
            "claude" | "claude-code" => "claude".into(),
            "cursor" => "cursor".into(),
            "gemini" | "gemini-cli" => "gemini".into(),
            _ => String::new(),
        }
    }

    pub(crate) fn is_external_agent(&self, aid: i64) -> bool {
        aid > 0 && self.db.get("select coalesce(role,'') as role, coalesce(kind,'') as kind from agents where id=?", args!(aid))
            .is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude")
    }

    pub(crate) fn is_hive_managed_worker(&self, aid: i64) -> bool {
        aid > 0 && self.db.get("select coalesce(role,'') as role, coalesce(kind,'') as kind from agents where id=?", args!(aid))
            .is_some_and(|a| s(&a["role"]) != "external" && s(&a["kind"]) != "claude")
    }

    pub(crate) fn is_worker_running(&self, aid: i64) -> bool {
        aid > 0 && self.running.lock().unwrap().contains_key(&aid)
    }

    pub(crate) fn runner_epoch(&self, aid: i64) -> u64 {
        if aid <= 0 { return 0; }
        self.runner_epoch.lock().unwrap().get(&aid).copied().unwrap_or(0)
    }

    pub(crate) fn bump_runner_epoch(&self, aid: i64) -> u64 {
        if aid <= 0 { return 0; }
        let next = {
            let mut g = self.runner_epoch.lock().unwrap();
            let e = g.entry(aid).or_insert(0);
            *e = e.saturating_add(1);
            *e
        };
        self.evidence.lock().unwrap().remove(&aid);
        self.last.lock().unwrap().remove(&aid);
        self.call_loops.lock().unwrap().remove(&aid);
        self.nudges.lock().unwrap().remove(&aid);
        self.rechecked.lock().unwrap().remove(&aid);
        next
    }

    pub(crate) fn fence_external_agent(&self, aid: i64) -> Result<(), String> {
        if aid > 0 && (self.is_hive_managed_worker(aid) || self.is_worker_running(aid)) {
            return Err(format!(
                "Fenced stale external runner for session agent #{aid}: ownership moved to a Hive worker (epoch {}). Stop immediately and do not invoke Hive tools on this session.",
                self.runner_epoch(aid)
            ));
        }
        Ok(())
    }

    pub(crate) fn fence_external_session(&self, session: &str) -> Result<(), String> {
        if session.trim().is_empty() { return Ok(()); }
        if let Some((aid, _)) = crate::ops::resolve_session_agent(self, session) {
            return self.fence_external_agent(aid);
        }
        Ok(())
    }

    pub(crate) fn fence_external_task(&self, tid: i64) -> Result<(), String> {
        if tid <= 0 { return Ok(()); }
        let aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(tid))
            .and_then(|r| r["aid"].as_i64())
            .unwrap_or(0);
        self.fence_external_agent(aid)
    }

    pub(super) fn current_runner_owner(&self, agent: i64) -> RunnerOwner {
        if self.is_external_agent(agent) { RunnerOwner::External } else { RunnerOwner::Native }
    }

    pub(super) fn current_evidence(&self, agent: i64) -> TurnEvidence {
        let (epoch, owner) = (self.runner_epoch(agent), self.current_runner_owner(agent));
        self.evidence
            .lock()
            .unwrap()
            .get(&agent)
            .filter(|e| e.runner_epoch == epoch && e.runner_owner == owner)
            .cloned()
            .unwrap_or(TurnEvidence { runner_epoch: epoch, runner_owner: owner, ..Default::default() })
    }

    pub(super) fn with_evidence_mut<R>(&self, agent: i64, f: impl FnOnce(&mut TurnEvidence) -> R) -> R {
        let (epoch, owner) = (self.runner_epoch(agent), self.current_runner_owner(agent));
        let mut g = self.evidence.lock().unwrap();
        let ev = g.entry(agent).or_insert_with(|| TurnEvidence { runner_epoch: epoch, runner_owner: owner, ..Default::default() });
        if ev.runner_epoch != epoch || ev.runner_owner != owner {
            *ev = TurnEvidence { runner_epoch: epoch, runner_owner: owner, ..Default::default() };
        }
        f(ev)
    }

    pub(crate) fn is_task_tracker_error(err: &str) -> bool {
        err.contains("Hive task tracker:")
    }

    pub(crate) fn is_policy_gate_error(err: &str) -> bool {
        let e = err.trim();
        Self::is_task_tracker_error(e)
            || e.contains("Fenced stale ")
            || e.starts_with("Coordinator conflict")
            || e.contains("coordinator_conflict")
            || e.starts_with("A floating approval popup is already active")
            || e.starts_with("Blocked one-way door [approval=")
            || e.starts_with("Blocked background macOS window")
    }
}
