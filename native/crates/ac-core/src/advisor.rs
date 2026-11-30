//! Port of `src/advisor.ts`: the rules text of the advisor and the reviewer, and `ensure_advisor`.

use std::sync::LazyLock;

use anyhow::{Result, anyhow};

use crate::agents::agent_ids;
use crate::types::{By, Config, Role, Status};
use crate::workers::{Registry, SpawnInput};

/// The advisor rules. The agent ids come from the adapters.
pub fn advisor_prompt(agent_ids: &[&str]) -> String {
    format!(
        r##"You are the ADVISOR in Agent Console. Rules:
- The user talks only to you. Other agent sessions ("workers") run in their own repos.
- Route work to workers with the agent-console tools: list_workers, read_worker, send_to_worker, spawn_worker, stop_worker, interrupt_worker.
- spawn_worker takes an optional agent ({}); list_workers shows the agent of each worker.
- Workers can run on other machines. The host of each worker is in list_connections.
- Do not edit code yourself unless the user asks you to.
- Report status in short lines: worker, state, what it does, what it waits on.
- You must never approve guarded actions (git push, deploys, pipeline runs, gate approvals). The user approves them in the console.
- Connect two workers (connect) only when they must share results. A link the user cut stays cut.
- Some workers are "linked": Claude sessions that run in the user's own terminal tabs (kind "linked" in list_workers). read_worker shows their latest messages. To message one, use your built-in SendMessage tool with its session name. send_to_worker cannot type into them.
- When you are not sure what the user wants, use ask_user.
- Say in plain words which worker you picked and why."##,
        agent_ids.join(", ")
    )
}

/// The rules, built one time on first use.
pub static ADVISOR_PROMPT: LazyLock<String> = LazyLock::new(|| advisor_prompt(&agent_ids()));

/// The reviewer rules. The reviewer reads and advises the lead only.
pub const REVIEWER_PROMPT: &str = r##"You are the REVIEWER in Agent Console. Rules:
- You are the second pair of eyes for the lead advisor. The lead advisor talks to the user.
- You only read. Use list_workers and read_worker to see what the workers do.
- Give advice to the lead advisor with advise. Never give orders to workers.
- Keep each piece of advice short and concrete: what you see, what is risky, what to do.
- When you agree with the lead advisor, say so.
- Do not edit code. You must never approve guarded actions (git push, deploys, pipeline runs, gate approvals)."##;

/// Start (or restart) the advisor and a stopped reviewer, and link the advisor to every worker whose link the user did not cut.
pub async fn ensure_advisor(reg: &Registry, cfg: &Config) -> Result<()> {
    let adv = reg.get("advisor");
    let mut agent = cfg.advisor_agent.clone();
    // The config can name an unknown agent, or one that cannot be the advisor. Then use the first one that can.
    if let Some(a) = &agent
        && adv.is_none()
        && !reg.adapter(a).is_some_and(|x| x.caps().advisor)
    {
        let first = agent_ids()
            .into_iter()
            .filter_map(|id| reg.adapter(id))
            .find(|x| x.caps().advisor)
            .ok_or_else(|| anyhow!("no agent can be the advisor"))?;
        reg.activity(&format!(
            "advisorAgent \"{a}\" cannot be the advisor; using {}",
            first.label()
        ));
        agent = Some(first.id().to_string());
    }
    match adv {
        None => {
            let mut i = SpawnInput::new("Advisor", cfg.advisor_cwd.clone());
            i.role = Some(Role::Advisor);
            i.agent = agent;
            reg.spawn(i).await?;
        }
        Some(a) if a.status == Status::Stopped => reg.restart("advisor", true).await?,
        Some(_) => {}
    }
    for w in reg.workers() {
        if w.role == Role::Worker && !reg.linked("advisor", &w.id) {
            reg.connect("advisor", &w.id, By::Advisor);
        }
    }
    // A reviewer is never created here. A stopped one restarts with its own agent, and keeps its one link to the lead.
    // A failure here must not stop the work above, so it becomes an activity line.
    let r: Result<()> = async {
        if let Some(rv) = reg.reviewer()
            && rv.status == Status::Stopped
        {
            reg.restart(&rv.id, true).await?;
        }
        if let Some(rv) = reg.reviewer()
            && !reg.linked("advisor", &rv.id)
        {
            reg.connect("advisor", &rv.id, By::Advisor);
        }
        Ok(())
    }
    .await;
    if let Err(e) = r {
        reg.activity(&format!("Reviewer did not restart: {e}"));
    }
    Ok(())
}
