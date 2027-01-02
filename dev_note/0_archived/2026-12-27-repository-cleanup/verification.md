# Verification scope

Both hosts started from `a544195`. The Windows checks use a disposable Git copy so that
the ordinary checkout and installed app stay independent of the test run.

| Check | Evidence |
|---|---|
| Mac Builder baseline | `1798404191358511000-19782`, doctor and 9 adapter tests |
| Mac Builder after restructuring | `1798405073652162000-35675`, doctor, 12 adapter tests and Clippy |
| Test workflow and delivery | `run-2b551438185140eeb75c89afc738f5c6`, 48 cases |
| Scan, SFTP and progress | `run-a8312fdbed8d40639383de4007380c41`, 119 iteration cases |
| Desktop review and execution | `run-abb0761783ed49069b7e6aada03dd4fb`, 173 integration cases |
| Regenerated frontend | `run-5b5341c0fe434d84b8f604d42a373a11`, reviewed both Vite entry points |

The selected checks overlap. Their counts must not be added to the full suite.
An offline run verifies the generated bindings and both embedded webviews. It does not
authorize an Apply or establish connectivity to a live server. Check native delivery,
live transfers and visual behavior separately.

[Plan](plan.md) · [Test selection](../../../docs/TESTING.md)
