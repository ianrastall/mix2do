# Mix2DO architecture

| Target | Links | Responsibility |
| --- | --- | --- |
| `core` | Standard library | Domain model, formats and long-running work |
| `core_c` | `core` | Versioned C ABI (`mix2do_c.dll`) for consumers outside this repository |
| `cli` | `core` | `mix2do-cli` for headless operations and benchmarks |
| `viewmodels` | `core`, Qt Core and Gui | State, commands and item models |
| `app` | `viewmodels`, `titania::ui`, Qt Widgets | The `Mix2DO.exe` desktop app |

Add `services` (Qt Core, child processes and downloads) when the app first needs one. The app's AppUserModelID is `Titania.Mix2DO`. Settings live under `HKCU\Software\Titania\Mix2DO`.

## Tests

| Test | Covers |
| --- | --- |
| `core.version` | The Qt-free core |
| `c_abi.version` | The C ABI from a C caller |
| `cli.version` | The CLI reports the project version |
| `viewmodels.main` | The main view model under `QCoreApplication` |
| `app.smoke` | The app starts offscreen, opens Settings and exits |
| `style.check` | `app` and `viewmodels` follow the Titania style rules |
