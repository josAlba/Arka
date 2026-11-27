//! "Salir de Arka" with copies in progress (SDD §14.15): "Hay 2 copias en curso: ¿esperar a
//! que terminen, cancelarlas o volver?". The decisions are pure; the app shows a native
//! dialog (it works with the window hidden, unlike an in-app one) and acts on the answer.

/// What the user answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitChoice {
    /// Wait for the copies and restores to end, launching no new scheduled ones, then quit.
    Wait,
    /// Cancel them (the ordered shutdown cleans up) and quit.
    Cancel,
    /// Do not quit.
    Back,
}

/// What to do after "Salir".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitAction {
    /// Nothing in progress: ordered shutdown now.
    ExitNow,
    /// Ask with this question.
    Ask(String),
    /// Suspend the scheduler and quit when nothing is in progress.
    WaitThenExit,
    /// Ordered shutdown now (it cancels the copies in progress).
    CancelThenExit,
    Stay,
}

/// Labels of the three buttons (the first is the default).
pub const WAIT: &str = "Esperar a que terminen";
pub const CANCEL: &str = "Cancelarlas";
pub const BACK: &str = "Volver";

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// "Salir" was chosen with `runs` copies and `restores` restores in progress.
#[must_use]
pub fn on_quit(runs: usize, restores: usize) -> QuitAction {
    if runs + restores == 0 {
        return QuitAction::ExitNow;
    }
    let what = match (runs, restores) {
        (0, r) => plural(r, "restauración en curso", "restauraciones en curso"),
        (c, 0) => plural(c, "copia en curso", "copias en curso"),
        (c, r) => format!(
            "{} y {}",
            plural(c, "copia", "copias"),
            plural(r, "restauración en curso", "restauraciones en curso")
        ),
    };
    let them = if runs + restores == 1 {
        "esperar a que termine, cancelarla o volver"
    } else {
        "esperar a que terminen, cancelarlas o volver"
    };
    QuitAction::Ask(format!("Hay {what}: ¿{them}?"))
}

/// The answer, from the label of the pressed button (`None`: the dialog was closed).
#[must_use]
pub fn choice_from_label(label: Option<&str>) -> QuitChoice {
    match label {
        Some(WAIT) => QuitChoice::Wait,
        Some(CANCEL) => QuitChoice::Cancel,
        _ => QuitChoice::Back,
    }
}

/// What the answer means.
#[must_use]
pub const fn after(choice: QuitChoice) -> QuitAction {
    match choice {
        QuitChoice::Wait => QuitAction::WaitThenExit,
        QuitChoice::Cancel => QuitAction::CancelThenExit,
        QuitChoice::Back => QuitAction::Stay,
    }
}

/// While waiting: quit once nothing is in progress.
#[must_use]
pub const fn done_waiting(runs: usize, restores: usize) -> bool {
    runs + restores == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quits_at_once_when_idle() {
        assert_eq!(on_quit(0, 0), QuitAction::ExitNow);
    }

    #[test]
    fn asks_with_what_is_in_progress() {
        assert_eq!(
            on_quit(2, 0),
            QuitAction::Ask(
                "Hay 2 copias en curso: ¿esperar a que terminen, cancelarlas o volver?".into()
            )
        );
        assert_eq!(
            on_quit(1, 0),
            QuitAction::Ask(
                "Hay 1 copia en curso: ¿esperar a que termine, cancelarla o volver?".into()
            )
        );
        assert_eq!(
            on_quit(0, 1),
            QuitAction::Ask(
                "Hay 1 restauración en curso: ¿esperar a que termine, cancelarla o volver?".into()
            )
        );
        assert_eq!(
            on_quit(1, 2),
            QuitAction::Ask(
                "Hay 1 copia y 2 restauraciones en curso: ¿esperar a que terminen, cancelarlas o volver?"
                    .into()
            )
        );
    }

    #[test]
    fn every_answer() {
        assert_eq!(choice_from_label(Some(WAIT)), QuitChoice::Wait);
        assert_eq!(choice_from_label(Some(CANCEL)), QuitChoice::Cancel);
        assert_eq!(choice_from_label(Some(BACK)), QuitChoice::Back);
        assert_eq!(choice_from_label(None), QuitChoice::Back, "closed");
        assert_eq!(choice_from_label(Some("Ok")), QuitChoice::Back);
        assert_eq!(after(QuitChoice::Wait), QuitAction::WaitThenExit);
        assert_eq!(after(QuitChoice::Cancel), QuitAction::CancelThenExit);
        assert_eq!(after(QuitChoice::Back), QuitAction::Stay);
        assert!(!done_waiting(1, 0));
        assert!(!done_waiting(0, 1));
        assert!(done_waiting(0, 0));
    }
}
