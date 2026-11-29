//! Shells in two to four pods on one page, divided like their logs. Every shell keeps its own input: what's
//! typed goes only to the one that was clicked, which is marked. There is no typing in all of them at once, on
//! purpose: people use this on live clusters as admin. Like one shell, they don't need the cluster unlocked; one
//! question names every pod before they open (`ASK_FIRST`).

use super::split::{part_color, Split, SplitKind, SplitPod};
use super::*;
use super::terminal::Dock;
use std::collections::BTreeSet;

/// One question before shells open in several pods, naming them all. (false: they open at once, like one shell.)
pub(super) const ASK_FIRST: bool = true;

/// What happens on "Shells…": the question, or opening them.
#[derive(Debug, PartialEq)]
pub(super) enum ShellsGo {
    Ask,
    Open,
}

/// Whether to ask first. The lock isn't part of it: a shell is the person's own, as with one pod.
pub(super) fn shells_go(ask_first: bool) -> ShellsGo {
    if ask_first {
        ShellsGo::Ask
    } else {
        ShellsGo::Open
    }
}

pub(super) struct ShellPart {
    pub pod: SplitPod,
    pub dock: Dock,
    /// Why its shell couldn't start.
    pub error: Option<String>,
}

/// What runs `kubectl exec` for a shell in a pod: the same for one shell and for several.
pub(super) fn exec_args(sel: &Selected, container: &str, windows: bool) -> Vec<String> {
    let mut args: Vec<String> = vec!["--context".into(), sel.ctx.clone(), "exec".into(), "-n".into(), sel.ns.clone(), sel.name.clone()];
    if !container.is_empty() {
        args.push("-c".into());
        args.push(container.to_string());
    }
    args.extend(["--stdin".to_string(), "--tty".to_string(), "--".to_string()]);
    args.extend(shell_program(windows).iter().map(|x| x.to_string()));
    args
}

/// Which shell gets what's typed, after the parts were drawn: `after` says which ones took the keyboard (a
/// click in them) or kept it. A shell that was just clicked wins; one that lost it (a click elsewhere) leaves
/// none. Never more than one.
pub(super) fn next_focus(cur: Option<usize>, after: &[bool]) -> Option<usize> {
    if let Some(i) = after.iter().enumerate().position(|(i, on)| *on && Some(i) != cur) {
        return Some(i);
    }
    cur.filter(|c| after.get(*c).copied().unwrap_or(false))
}

/// Which shells may take the keyboard: only the focused one.
pub(super) fn focus_flags(focus: Option<usize>, n: usize) -> Vec<bool> {
    (0..n).map(|i| Some(i) == focus).collect()
}

/// The pods that can't have a shell: not running. (name, why)
pub(super) fn not_running(pods: &[SplitPod]) -> Vec<(String, String)> {
    pods.iter()
        .filter(|p| p.phase != "Running")
        .map(|p| (p.sel.name.clone(), if p.phase.is_empty() { "isn't there any more".to_string() } else { format!("is {}", p.phase) }))
        .collect()
}

/// The confirmation's words: every pod, its namespace, container and cluster.
pub(super) fn ask_words(pods: &[SplitPod], clusters: bool) -> String {
    let mut l = vec![format!("A shell in each of these {} pods, as your account (kubectl exec):", pods.len())];
    for p in pods {
        let mut t = format!("• {}/{}", p.sel.ns, p.sel.name);
        if !p.shell_in.is_empty() {
            t.push_str(&format!(", container {}", p.shell_in));
        }
        if clusters {
            t.push_str(&format!(", in {}", ctx_label(&p.sel.ctx)));
        }
        l.push(t);
    }
    l.push("What you type goes only to the shell you clicked. Nothing is typed in all of them at once.".into());
    l.join("\n")
}

/// For pictures: made-up screens, no shell is started.
pub(super) fn pictures(pods: Vec<SplitPod>) -> Split {
    let mut s = Split::new(SplitKind::Shells);
    for p in pods {
        let mut dock = Dock::default();
        let prompt = format!("\x1b[1;32m{}\x1b[0m:\x1b[36m/app\x1b[0m$ ", p.sel.name);
        let text = format!("{prompt}hostname\n{}\n{prompt}ls\nconfig  data  logs  server\n{prompt}", p.sel.name);
        dock.picture(&p.sel.name, &p.sel.ctx, &text);
        dock.focused = false;
        s.shells.push(ShellPart { pod: p, dock, error: None });
    }
    // The second one is where typing goes, to show how that looks.
    if s.shells.len() > 1 && std::env::var("KUBEDOG_SHOT_FOCUS").is_ok() {
        s.focus = Some(1);
    }
    s
}

impl KubedogApp {
    /// Shells for what's ticked: only running pods, after one question; the lock isn't asked, as for one shell.
    pub(super) fn ask_shells(&mut self, pods: Vec<SplitPod>) {
        if self.demo {
            return self.toast("Demo data: shells are turned off.".into(), true);
        }
        let bad = not_running(&pods);
        if !bad.is_empty() {
            let l: Vec<String> = bad.iter().map(|(n, w)| format!("{n} {w}")).collect();
            return self.toast(format!("A shell needs a running pod: {}. Untick it and try again.", l.join("; ")), true);
        }
        let ctxs: BTreeSet<String> = pods.iter().map(|p| p.sel.ctx.clone()).collect();
        let Some(ctx) = pods.first().map(|p| p.sel.ctx.clone()) else { return };
        match shells_go(ASK_FIRST) {
            ShellsGo::Open => self.start_shells(pods),
            // The question only, not `request`: that would ask for the lock.
            ShellsGo::Ask => {
                let body = ask_words(&pods, ctxs.len() > 1);
                let title = format!("Open {} shells", pods.len());
                self.dialog = Some(Dialog::Confirm { title, body, button: "Open shells".into(), danger: false, action: Action::Shells { ctx, pods } });
            }
        }
    }

    /// Confirmed: one built-in terminal per pod, on the divided page.
    pub(super) fn start_shells(&mut self, pods: Vec<SplitPod>) {
        // Never in a picture, even when a scripted mouse clicks the confirmation.
        if self.screenshot.is_some() || self.demo {
            return;
        }
        let Some((program, first)) = self.kubectl.program() else {
            return self.toast("kubectl was not found on this computer".into(), true);
        };
        let env = self.builtin_env();
        let mut s = Split::new(SplitKind::Shells);
        for p in pods {
            let mut args = first.clone();
            args.extend(exec_args(&p.sel, &p.shell_in, p.windows));
            let mut dock = Dock::default();
            let title = format!("{}/{}", p.sel.ns, p.sel.name);
            let error = dock.spawn_for(title, &program, &args, &env, None, &self.egui_ctx, p.sel.ctx.clone(), None).err();
            dock.focused = false;
            s.shells.push(ShellPart { pod: p, dock, error });
        }
        self.split = Some(s);
        self.view = View::Resource(Kind::Pods);
    }

    /// The keyboard is one of these shells'.
    pub(super) fn split_typing(&self) -> bool {
        self.split_shown() && self.split.as_ref().map(|s| s.kind == SplitKind::Shells && s.focus.is_some()).unwrap_or(false) && self.dialog.is_none() && self.palette.is_none()
    }

    pub(super) fn split_shells(&mut self, ui: &mut Ui, clusters: bool) {
        // One keyboard for the whole app: when the built-in terminal at the bottom has it (⌘J, its tab), none
        // of these shells has.
        if self.term.open && self.term.focused {
            if let Some(s) = self.split.as_mut() {
                s.focus = None;
            }
        }
        let focus = self.split.as_ref().and_then(|s| s.focus);
        // Over a question or the search, no shell takes keys (and none is chosen by them).
        let blocked = self.dialog.is_some() || self.palette.is_some();
        ui.horizontal_wrapped(|ui| {
            let t = match focus {
                Some(i) => format!("Typing goes to shell {} only, the one with the coloured frame. Click outside the shells to stop typing.", i + 1),
                None => "Click a shell to type in it. What you type goes to that one only, never to all of them.".to_string(),
            };
            ui.label(RichText::new(t).size(z(12.0)).color(if focus.is_some() { TEXT_DEFAULT() } else { TEXT_SUBTLE() }));
        });
        ui.add_space(4.0);
        let n = self.split.as_ref().map(|s| s.shells.len()).unwrap_or(0);
        let full = self.split.as_ref().and_then(|s| s.full);
        // Only the focused one may take the keyboard.
        if let Some(s) = self.split.as_mut() {
            for (p, on) in s.shells.iter_mut().zip(focus_flags(if blocked { None } else { focus }, n)) {
                p.dock.focused = on;
            }
        }
        let mut after: Vec<bool> = vec![false; n];
        self.split_room(ui, n, full, false, |app, ui, i| {
            let Some(pod) = app.split.as_ref().and_then(|s| s.shells.get(i)).map(|p| p.pod.clone()) else { return };
            let (alive, on, error) = app.split.as_ref().and_then(|s| s.shells.get(i)).map(|p| (p.dock.tabs().0.first().map(|t| t.1).unwrap_or(false), p.dock.focused, p.error.clone())).unwrap_or((false, false, None));
            let body = app.split_title(ui, i, &pod, clusters, on, |_, ui| {
                if error.is_some() {
                    ui.label(RichText::new("couldn't start").size(z(11.5)).color(DANGER()));
                } else if on {
                    ui.label(RichText::new("⌨ typing here").size(z(11.5)).strong().color(part_color(i)));
                } else if alive {
                    ui.label(RichText::new("click to type").size(z(11.5)).color(TEXT_PLACEHOLDER()));
                } else {
                    ui.label(RichText::new("ended").size(z(11.5)).color(TEXT_PLACEHOLDER()));
                }
                if !pod.shell_in.is_empty() {
                    ui.label(RichText::new(&pod.shell_in).size(z(11.5)).color(TEXT_SUBTLE()));
                }
            });
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("shell-body", i)).max_rect(body).layout(Layout::top_down(Align::Min)));
            if let Some(e) = error {
                child.add(egui::Label::new(RichText::new(format!("The shell couldn't start: {e}")).size(z(12.5)).color(DANGER())).wrap());
                return;
            }
            if let Some(p) = app.split.as_mut().and_then(|s| s.shells.get_mut(i)) {
                p.dock.screen(&mut child, 12.5);
                after[i] = p.dock.focused;
            }
        });
        let next = if blocked { focus } else { next_focus(focus, &after) };
        if next.is_some() {
            // A click in one of these takes the keyboard from the terminal at the bottom too; going back to
            // work in a shell takes back a Back that was asked.
            self.term.focused = false;
            if let Some(s) = self.split.as_mut() {
                s.leaving = false;
            }
        }
        if let Some(s) = self.split.as_mut() {
            s.focus = next;
            for (p, on) in s.shells.iter_mut().zip(focus_flags(next, n)) {
                p.dock.focused = on;
            }
        }
        // What runs in them can change without anything being clicked.
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pod(name: &str, phase: &str) -> SplitPod {
        SplitPod { sel: Selected { ctx: "shop".into(), kind: Kind::Pods, ns: "shop".into(), name: name.into() }, containers: vec!["app".into()], shell_in: "app".into(), windows: false, phase: phase.into() }
    }

    #[test]
    fn input_goes_to_exactly_one_shell() {
        // Nothing clicked yet: none.
        assert_eq!(next_focus(None, &[false, false, false]), None);
        // A click in the second.
        assert_eq!(next_focus(None, &[false, true, false]), Some(1));
        // It keeps it.
        assert_eq!(next_focus(Some(1), &[false, true, false]), Some(1));
        // A click in the third: the second gave it up in the same click, or hasn't yet; the third has it.
        assert_eq!(next_focus(Some(1), &[false, true, true]), Some(2));
        assert_eq!(next_focus(Some(1), &[false, false, true]), Some(2));
        // A click outside every shell: none.
        assert_eq!(next_focus(Some(2), &[false, false, false]), None);
        // Never more than one may take the keyboard.
        for f in [None, Some(0), Some(1), Some(3)] {
            let flags = focus_flags(f, 4);
            assert_eq!(flags.iter().filter(|x| **x).count(), f.map(|_| 1).unwrap_or(0));
            assert_eq!(flags.iter().position(|x| *x), f);
        }
        // A focus past the end (a part went) takes nothing.
        assert_eq!(focus_flags(Some(5), 4), vec![false; 4]);
    }

    #[test]
    fn asked_once_never_the_lock() {
        assert_eq!(shells_go(true), ShellsGo::Ask);
        assert_eq!(shells_go(false), ShellsGo::Open);
        assert!(ASK_FIRST);
    }

    #[test]
    fn a_shell_needs_a_running_pod() {
        let l = not_running(&[pod("web-1", "Running"), pod("web-2", "Pending"), pod("web-3", "")]);
        assert_eq!(l, vec![("web-2".to_string(), "is Pending".to_string()), ("web-3".to_string(), "isn't there any more".to_string())]);
    }

    #[test]
    fn the_question_names_every_pod() {
        let mut b = pod("web-2", "Running");
        b.sel.ctx = "other".into();
        let w = ask_words(&[pod("web-1", "Running"), b], true);
        assert!(w.contains("2 pods"));
        assert!(w.contains("• shop/web-1, container app, in shop"));
        assert!(w.contains("• shop/web-2, container app, in other"));
        assert!(w.contains("goes only to the shell you clicked"));
    }

    #[test]
    fn exec_arguments() {
        let a = exec_args(&pod("web-1", "Running").sel, "app", false);
        assert_eq!(&a[..9], ["--context", "shop", "exec", "-n", "shop", "web-1", "-c", "app", "--stdin"]);
        assert!(a.contains(&"--tty".to_string()) && a.contains(&"--".to_string()));
        assert!(exec_args(&pod("web-1", "Running").sel, "", true).ends_with(&["powershell".to_string(), "-NoLogo".to_string()]));
    }
}
