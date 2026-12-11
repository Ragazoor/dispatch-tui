use super::*;

/// The feed-provenance skip the merge runbooks no longer render
/// (`EveryMergeRunbookChecksTheAuthorAgainstTheConfiguredBots`).
const AUTHOR_CLAIM: &str = "Do not re-check the PR author";

fn bots() -> BotLogins {
    BotLogins::parse(
        "BOT_AUTHORS=(\"app/kognic-renovate\" \"app/dependabot\")\n\
         RELEASE_BOT_AUTHORS=(\"app/kognic-gha-release-bot\")\n",
    )
    .unwrap()
}

mod cve;
mod design_step;
mod learn_step;
mod preamble;
mod release_please;
mod review;
