//! Desktop operations run on action dispatch, never in the mouse hook or UIA worker.
use arem_core::BuiltinCommand;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{IShellDispatch4, Shell};
use windows::Win32::UI::WindowsAndMessaging::{
    CascadeWindows, MDITILE_HORIZONTAL, MDITILE_SKIPDISABLED, MDITILE_VERTICAL, MDITILE_ZORDER,
    TILE_WINDOWS_HOW, TileWindows,
};

use crate::{WinError, dialog::StaApartment};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WindowCommand {
    ToggleDesktop,
    Minimize,
    UndoMinimize,
    Cascade,
    Tile(TILE_WINDOWS_HOW),
}

impl WindowCommand {
    pub(crate) fn from_builtin(command: BuiltinCommand) -> Option<Self> {
        match command {
            BuiltinCommand::ToggleDesktop => Some(Self::ToggleDesktop),
            BuiltinCommand::MinimizeAll => Some(Self::Minimize),
            BuiltinCommand::UndoMinimizeAll => Some(Self::UndoMinimize),
            BuiltinCommand::CascadeWindows => Some(Self::Cascade),
            BuiltinCommand::ShowWindowsStacked => Some(Self::Tile(MDITILE_HORIZONTAL)),
            BuiltinCommand::ShowWindowsSideBySide => Some(Self::Tile(MDITILE_VERTICAL)),
            _ => None,
        }
    }

    pub(crate) fn run(self) -> Result<(), WinError> {
        // User32 reports how many windows were arranged. Let Windows select
        // desktop windows and exclude tool windows and always-on-top windows.
        let arranged = match self {
            Self::Cascade => unsafe {
                CascadeWindows(None, MDITILE_SKIPDISABLED | MDITILE_ZORDER, None, None)
            },
            Self::Tile(direction) => unsafe {
                let flags = TILE_WINDOWS_HOW(direction.0 | MDITILE_SKIPDISABLED.0);
                TileWindows(None, flags, None, None)
            },
            Self::ToggleDesktop => return shell(|shell| unsafe { shell.ToggleDesktop() }),
            Self::Minimize => return shell(|shell| unsafe { shell.MinimizeAll() }),
            Self::UndoMinimize => return shell(|shell| unsafe { shell.UndoMinimizeALL() }),
        };
        if arranged == 0 {
            return Err(WinError::Unavailable(
                "Windows could not arrange any windows",
            ));
        }
        Ok(())
    }
}

fn shell(
    invoke: impl FnOnce(&IShellDispatch4) -> windows_core::Result<()>,
) -> Result<(), WinError> {
    let _apartment = match StaApartment::initialize() {
        Ok(sta) => Some(sta),
        // The background executor may already have initialized COM in MTA.
        Err(error) if error.code() == RPC_E_CHANGED_MODE => None,
        Err(error) => return Err(error.into()),
    };
    let shell: IShellDispatch4 = unsafe { CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER) }?;
    invoke(&shell)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_only_window_commands_without_touching_the_desktop() {
        for (command, expected) in [
            (BuiltinCommand::ToggleDesktop, WindowCommand::ToggleDesktop),
            (BuiltinCommand::MinimizeAll, WindowCommand::Minimize),
            (BuiltinCommand::UndoMinimizeAll, WindowCommand::UndoMinimize),
            (BuiltinCommand::CascadeWindows, WindowCommand::Cascade),
            (
                BuiltinCommand::ShowWindowsStacked,
                WindowCommand::Tile(MDITILE_HORIZONTAL),
            ),
            (
                BuiltinCommand::ShowWindowsSideBySide,
                WindowCommand::Tile(MDITILE_VERTICAL),
            ),
        ] {
            assert_eq!(WindowCommand::from_builtin(command), Some(expected));
        }
        assert_eq!(
            WindowCommand::from_builtin(BuiltinCommand::OpenStudio),
            None
        );
        assert_eq!(
            WindowCommand::from_builtin(BuiltinCommand::ReloadConfig),
            None
        );
    }
}
