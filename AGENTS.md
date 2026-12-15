# Notes for coding agents

Arko Studio is a desktop app for Arko built on GPUI Kit. See [Contributing](CONTRIBUTING.md) for how to run the tests, check screenshot goldens, and build against local checkouts of GPUI Kit, Arko, and Arko Framework.

- Include a test for every change in behaviour. Interaction tests use element IDs to drive windows. For visual changes, update the goldens with `UPDATE_GOLDENS=1 cargo test --locked --test screenshots` and check them in light and dark themes.
- Use made-up names and paths such as `/home/ada/src/arko` in tests, fixtures, examples, docs, and goldens. Never use those of a real machine or person.
- Use `<area>: <behaviour sentence>` for commit subjects. For example, `settings: every Settings page follows the saves of session names`. If goldens change, name them in the body and explain why. Commit messages are public. Describe what changed and why for any user of the project.
- Use theme tokens for every colour, radius, and spacing value. Check each screen in all bundled themes, light and dark. Prefer the kit's components and Studio's existing patterns to new ones. If the fix belongs in the kit or in Arko, make it there.
- Follow Arko's `docs/interface-design.md` and the kit's design guides. Draw every state a screen can reach before building it. Include a row or control only when it earns its place.
- Use crates.io for every dependency. Keep local overrides in the ignored `.cargo/config.toml` and out of `Cargo.lock`.
- When a function prepares a struct for a new phase (for example, when a session reopens), destructure it by naming every field. Reset the fields whose values expire at the end of the phase. Bind the others as `field: _` instead of using `..`. Adding a field will then cause a compile error until you decide whether to reset it.
- If a struct has many fields and several such phases, group fields that reset together in a separate struct. Reset the group with `Default::default()`.
