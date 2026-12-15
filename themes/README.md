# Color themes

Arko Studio includes the GPUI Kit themes in this folder. Each JSON file names the author of the
color scheme. Some files also link to the source. See [NOTICE](../NOTICE) and
[LICENSE-APACHE](LICENSE-APACHE) for attribution and licensing.

To add a theme, copy a JSON file such as [macos-classic.json](macos-classic.json) into the
`themes` subfolder of your [Arko data folder](../docs/configuration.md#shared-arko-folder).
Name the theme and each variant, then edit the colors. The `$schema` field links to the GPUI Kit
schema. If you reuse the name of a bundled theme, your theme replaces it.

Studio watches the folder for changes. Arko in the terminal reads the same folder. Choose the light
and dark variants in **Settings › Appearance**.
