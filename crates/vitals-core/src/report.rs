//! Makes `report.html`. It is one file that works offline, so that players can send it to others.

use crate::diagnosis::{diagnose, playback, suggestion};
use crate::run::Run;

const PAGE: &str = include_str!("report.html");

pub fn html(run: &Run, rival: Option<&Run>) -> String {
    let d = diagnose(run);
    let data = serde_json::json!({
        "run": run,
        "rival": rival.filter(|r| run.mismatch(r).is_none()),
        "shown": run.shown_fps(),
        "headline": d.headline,
        "advice": d.advice,
        "playback": playback(run),
        "suggestion": suggestion(run),
        "causes": run.scenes.iter().map(|s| s.hitches.iter().map(|h| h.cause.words()).collect::<Vec<_>>()).collect::<Vec<_>>(),
    });
    // Routes can be shared, so a name in one must not be able to end the script and add its own.
    PAGE.replace("/*DATA*/null", &data.to_string().replace('<', "\\u003c"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_cannot_break_out() {
        let run = crate::run::Run {
            route: "</script><b>".into(),
            ..Default::default()
        };
        let page = super::html(&run, None);
        assert!(!page.contains("</script><b>") && !page.contains("/*DATA*/null"));
    }
}
