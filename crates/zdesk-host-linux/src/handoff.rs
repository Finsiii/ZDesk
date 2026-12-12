use std::{future::Future, sync::Mutex};

use anyhow::{Context, Result, ensure};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct Handoff {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    waiting: Option<String>,
    active: Option<(String, watch::Sender<bool>)>,
}

pub(super) struct Waiting<'a> {
    handoff: &'a Handoff,
    device: String,
}

pub(super) struct Active<'a> {
    handoff: &'a Handoff,
    released: watch::Receiver<bool>,
}

impl Handoff {
    pub(super) fn queue(&self, device: String) -> Result<Waiting<'_>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("Handoff unavailable"))?;
        ensure!(
            state.waiting.is_none(),
            "A trusted device is already waiting"
        );
        state.waiting = Some(device.clone());
        Ok(Waiting {
            handoff: self,
            device,
        })
    }

    pub(super) fn candidate(&self) -> Option<String> {
        let state = self.state.lock().ok()?;
        let (active, _) = state.active.as_ref()?;
        state
            .waiting
            .as_ref()
            .filter(|device| *device != active)
            .cloned()
    }

    pub(super) fn active_device(&self) -> Option<String> {
        self.state
            .lock()
            .ok()?
            .active
            .as_ref()
            .map(|(device, _)| device.clone())
    }

    pub(super) fn revoke(&self, device: &str) -> Result<()> {
        let state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("Session control unavailable"))?;
        if let Some((active, release)) = &state.active
            && active == device
        {
            release.send_replace(true);
        }
        Ok(())
    }

    pub(super) fn activate(&self, device: String) -> Result<Active<'_>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("Session control unavailable"))?;
        ensure!(state.active.is_none(), "A session is already active");
        let (release, released) = watch::channel(false);
        state.active = Some((device, release));
        Ok(Active {
            handoff: self,
            released,
        })
    }

    pub(super) fn approve(&self, device: &str) -> Result<()> {
        let state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("Handoff unavailable"))?;
        let (active, release) = state
            .active
            .as_ref()
            .context("There is no active desktop session")?;
        ensure!(
            active != device && state.waiting.as_deref() == Some(device),
            "The selected device is no longer waiting"
        );
        release.send_replace(true);
        Ok(())
    }
}

impl<'a> Waiting<'a> {
    pub(super) fn activate(self) -> Result<Active<'a>> {
        self.handoff.activate(self.device.clone())
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.handoff.state.lock() {
            state.waiting = None;
        }
    }
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.handoff.state.lock() {
            state.active = None;
        }
    }
}

pub(super) async fn run<T, F: Future<Output = T>>(
    active: Option<Active<'_>>,
    mut stopped: watch::Receiver<bool>,
    run: impl FnOnce(watch::Receiver<bool>) -> F,
) -> T {
    let Some(mut active) = active else {
        return run(stopped).await;
    };
    let (stop, stopping) = watch::channel(false);
    let run = run(stopping);
    tokio::pin!(run);
    tokio::select! {
        biased;
        _ = stopped.changed() => {}
        _ = active.released.changed() => {}
        result = &mut run => return result,
    }
    stop.send_replace(true);
    run.await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn revocation_only_releases_the_selected_device() -> Result<()> {
        let handoff = Handoff::default();
        let mut active = handoff.activate("phone".into())?;
        handoff.revoke("other")?;
        assert!(!active.released.has_changed()?);
        handoff.revoke("phone")?;
        assert!(*active.released.borrow_and_update());
        assert_eq!(handoff.active_device().as_deref(), Some("phone"));
        drop(active);
        assert!(handoff.active_device().is_none());
        Ok(())
    }

    #[tokio::test]
    async fn owner_approves_only_the_distinct_waiting_device() -> Result<()> {
        let handoff = Handoff::default();
        let first = handoff.queue("first".into())?.activate()?;
        assert!(handoff.candidate().is_none());
        let second = handoff.queue("second".into())?;
        assert!(handoff.queue("third".into()).is_err());
        assert!(handoff.approve("first").is_err());
        assert_eq!(handoff.candidate().as_deref(), Some("second"));
        let (_handle, stopped) = watch::channel(false);
        handoff.approve("second")?;
        run(Some(first), stopped, |mut released| async move {
            released.wait_for(|released| *released).await?;
            Ok::<_, anyhow::Error>(())
        })
        .await?;
        let _active = second.activate()?;
        assert!(handoff.candidate().is_none());
        Ok(())
    }
}
