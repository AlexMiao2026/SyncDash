use crate::project::cargo_environment;
use builder_core::{BuildError, BuildResult, BuildTier as Tier, Host, Runtime};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Package {
    LegacyInstaller,
    Installer(Tier),
    AppSelf(Tier),
}

impl Package {
    pub(crate) fn parse(command: &[String], host: Host) -> BuildResult<Option<Self>> {
        let package = match command {
            [action, target, args @ ..] if action == "build" && target == "installer" => match args
            {
                [] => Self::LegacyInstaller,
                [tier] => Self::Installer(Tier::parse(tier)?),
                _ => return Err(BuildError::new("build installer accepts at most one tier")),
            },
            [action, args @ ..] if action == "app-self" => {
                if host != Host::Macos {
                    return Err(BuildError::new("app-self is available only on macOS"));
                }
                Self::AppSelf(match args {
                    [] => Tier::Max,
                    [tier] => Tier::parse(tier)?,
                    _ => return Err(BuildError::new("app-self accepts at most one tier")),
                })
            }
            _ => return Ok(None),
        };
        Ok(Some(package))
    }

    pub(crate) fn tier(self) -> Tier {
        match self {
            Self::LegacyInstaller => Tier::Release,
            Self::Installer(tier) | Self::AppSelf(tier) => tier,
        }
    }

    pub(crate) fn phase(self, bundles: &str) -> String {
        let kind = match self {
            Self::AppSelf(_) => "SELF-USE APP",
            _ => "INSTALLER",
        };
        format!(
            "{kind} - SyncDash {} - tauri build ({bundles})",
            self.tier().output_label()
        )
    }

    pub(crate) fn environment(
        self,
        runtime: &Runtime,
    ) -> BuildResult<Vec<(String, Option<String>)>> {
        let mut environment =
            cargo_environment(runtime, &self.tier().release_environment(runtime.host()))?;
        // A tiered package may run over SSH. Tauri's image layout script
        // otherwise asks Finder for automation access in a non-GUI session.
        if matches!(self, Self::Installer(_)) && runtime.host() == Host::Macos {
            environment.push(("CI".into(), Some("true".into())));
            environment.push(("TAURI_BUNDLER_DMG_IGNORE_CI".into(), None));
        }
        Ok(environment)
    }

    pub(crate) fn build(self, runtime: &Runtime, bundles: &str) -> BuildResult<()> {
        runtime.phase(&self.phase(bundles), || {
            runtime.run(
                "npx",
                ["tauri", "build", "--bundles", bundles, "--", "--locked"],
                &runtime.path("Dev"),
                &self.environment(runtime)?,
            )
        })?;
        Ok(())
    }
}
