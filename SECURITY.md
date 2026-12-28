# Security policy

## Supported versions

Remex is at an early stage. Only the latest release and the `main` branch get
security fixes.

## Reporting a vulnerability

Please do not open a public issue. Report it in private instead: on GitHub, open
the **Security** tab of this repository and choose **Report a vulnerability**.

Useful to include:

- the version or commit of Remex, and the version of the system
- the steps, or a small file or package that shows the problem
- what an attacker could do with it

You should get an answer within a week. Once there is a fix, it is released
together with a security advisory, which names you if you like. Please keep the
problem to yourself until then.

## What counts

Plugins, in Lua as well as in Python, are not in a sandbox. They can do whatever
you can: read and change files, use the network and start programs. So can build
systems when you run them. Install only what you trust. That a plugin can do
these things is not a vulnerability. Packages of others in the
[list](docs/packages.md#the-list) were reviewed, but that is no guarantee. Please
report one that does harm in the same way as a vulnerability.

These are, for example:

- Opening a file or a folder runs code or starts a program from it.
- A package without plugins, such as a theme or a syntax, runs code.
- A file or package corrupts the memory of Remex.
- Remex writes to files that it was not asked to change.
- The optional Python, or a package from a list, is installed although its
  checksum is wrong.
- A package is installed without a question to the user, other than from
  the list of Remex.
