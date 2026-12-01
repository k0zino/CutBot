use std::{env, future::Future, path::Path, time::Duration};

use crate::{domain::StateError, store::Store};

#[derive(Clone, Copy)]
pub enum Engine {
    FilmCraft,
    EffectCraft,
    CuteCube,
}

impl Engine {
    fn limits(self) -> (&'static str, &'static str, &'static str, u64) {
        match self {
            Self::FilmCraft => (
                "FilmCraft",
                ".cutbot-filmcraft-render.lock",
                "CUTBOT_FILMCRAFT_RENDER_SECONDS",
                900,
            ),
            Self::EffectCraft => (
                "EffectCraft",
                ".cutbot-effectcraft-render.lock",
                "CUTBOT_EFFECTCRAFT_RENDER_SECONDS",
                900,
            ),
            Self::CuteCube => (
                "CuteCube",
                ".cutbot-cutecube-render.lock",
                "CUTBOT_CUTECUBE_RENDER_SECONDS",
                600,
            ),
        }
    }
}

pub async fn render<T>(
    workspace: &Path,
    engine: Engine,
    work: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let (name, lock, variable, default) = engine.limits();
    let seconds = match env::var(variable) {
        Ok(value) => value
            .parse::<u64>()
            .ok()
            .filter(|seconds| (1..=7_200).contains(seconds)),
        Err(env::VarError::NotPresent) => Some(default),
        Err(env::VarError::NotUnicode(_)) => None,
    }
    .ok_or(StateError::InvalidEngineBudget(variable))?;
    render_for(workspace, lock, name, Duration::from_secs(seconds), work).await
}

async fn render_for<T>(
    workspace: &Path,
    lock: &str,
    name: &'static str,
    timeout: Duration,
    work: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let store = Store::new(workspace.to_owned());
    let _permit = store.lock_execution(lock).await.map_err(|error| {
        if matches!(error.downcast_ref::<StateError>(), Some(StateError::Busy)) {
            StateError::EngineBusy(name).into()
        } else {
            error
        }
    })?;
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| StateError::EngineTimeout(name))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn render_slots_are_independent_and_released_after_timeouts() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path();
        let store = Store::new(path.to_owned());
        let (film, film_lock, _, _) = Engine::FilmCraft.limits();
        let (effects, effect_lock, _, _) = Engine::EffectCraft.limits();
        let duration = Duration::from_secs(1);
        let permit = store.lock_execution(film_lock).await.unwrap();
        let busy = render_for(path, film_lock, film, duration, async { Ok(()) })
            .await
            .unwrap_err();
        assert!(matches!(
            busy.downcast_ref::<StateError>(),
            Some(StateError::EngineBusy("FilmCraft"))
        ));
        render_for(path, effect_lock, effects, duration, async { Ok(()) })
            .await
            .unwrap();
        drop(permit);
        let timeout = render_for(
            path,
            film_lock,
            film,
            Duration::ZERO,
            std::future::pending::<anyhow::Result<()>>(),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            timeout.downcast_ref::<StateError>(),
            Some(StateError::EngineTimeout("FilmCraft"))
        ));
        render_for(path, film_lock, film, duration, async { Ok(()) })
            .await
            .unwrap();
    }
}
