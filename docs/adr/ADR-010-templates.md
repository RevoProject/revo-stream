# ADR-010: Template files

## Status
Accepted.

## Context
People want to give scenes and sources away as one file, with the images and other
files they use. The content should not be readable in passing, and it must be safe
to open a file from a stranger.

## Decision
A `.revotemplate` is an archive sealed with XChaCha20-Poly1305 behind a header with
the key derivation costs, salt, and nonce, which is authenticated too.

- With a password the key comes from Argon2id (64 MiB, 3 passes).
- Without one the key is derived from a constant in the source code. RevoStream is
  free software, so that is **not** protection: it keeps the content from casual
  looks and accidental damage. The dialog says that anybody can open it.

Sources are stored as libobs saves them (`obs_save_source`), because the flat
parameter map of scene collections loses nested settings. The engine describes and
creates; the interface packs, encrypts, and unpacks, so neither a large file nor key
derivation holds up the engine.

Importing:

- adds, and never replaces or shares what exists, also where names are the same;
- shows plugins that are missing; what needs them cannot be chosen, and filters of
  missing plugins are left out;
- hides browser sources until their address was looked at;
- empties paths that mean something only on the computer the template comes from;
- limits size, number of files, and the costs a file may ask for.

Exporting leaves out settings whose names say that they are credentials. Web
addresses stay, which may contain tokens; the dialog says so.

## Consequences
A forgotten password cannot be recovered. Nested scenes and groups are not part of
templates. Files are unpacked to `templates/` in the data directory and stay there
when the sources are removed. Other instances are only found on Unix, through a
socket in the runtime directory; elsewhere opening a file starts another one.
