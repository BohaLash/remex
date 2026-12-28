# Packages

A package is a folder with [plugins in Lua](plugins.md), color schemes, syntaxes,
snippets, key bindings and [other files](sublime.md#what-works-as-it-is).

## Install

Everything is in **Tools › Packages**, and in the command palette under
*Packages*:

| Command | |
|---|---|
| **Install** | Shows the packages of the [list](#the-list), or of [several](#other-lists) |
| **Install from Link** | Takes a link to a Git repository |
| **Install from Folder or Zip File** | Copies a package from the disk |
| **Update** | Looks for newer versions and lets you choose |
| **Remove** | Removes a package. Your settings for it stay |

Remex only looks for packages and newer versions when you use these commands,
never by itself.

> Packages are not in a sandbox. They can do whatever you can: read and change
> files, use the network and start programs. Install only what you trust.

### Links

A link leads to a repository, or to a branch, tag, folder or commit in it. Copy
it from the browser, or add a name after `#`:

| Link | Installs | Updates |
|---|---|---|
| `https://github.com/someone/tool` | the newest commit | yes |
| `https://github.com/someone/tool/tree/dev` | the branch `dev` | with the branch |
| `https://github.com/someone/tool#dev` | the same | with the branch |
| `https://github.com/someone/tool/tree/main/sub` | only the folder `sub` | with the branch |
| `https://github.com/someone/tool/commit/3f9c12a` | this commit | never |

This was tried with GitHub, GitLab and Bitbucket. Codeberg and other servers with
GitLab, Forgejo or Gitea should work as well. The repository has to be public. Git
is not needed.

### Where they are

Each package is an archive in `Native Packages`, next to the folder `Packages`.
It also contains where it came from. A file in `Packages/<Name>` replaces the one
with the same name in the archive.

Packages for Sublime Text with plugins in Python are not installed here, as they
often need libraries, too. Use Package Control for them, see
[Sublime Text packages](sublime.md#legacy-plugins). Those without plugins, such as
color schemes, work.

### Other lists

The setting `package_lists` has the addresses of the lists that **Install** and
**Update** use. Add one of your company or a community, or take that of Remex out:

```json
"package_lists": [
	"https://github.com/BohaLash/remex/releases/download/packages/",
	"https://example.org/tools/"
]
```

Packages from other lists are only installed after a question. Each package gets
its updates from the list that it came from, also if another one has a package
with the same name. If its list is taken out of the setting, it stays as it is.

A list is a folder on any server that everyone can read over `https`. It has the
archives, and a file `index.json`:

```json
{
	"packages": [
		{
			"name": "Shout",
			"version": "1.0.0",
			"description": "Makes the selected text loud",
			"file": "Shout-1.0.0.zip",
			"sha256": "…"
		}
	]
}
```

`name` has to be that in the `remex.json` of the archive. An update is whatever
has another checksum than the installed archive. A copy of the repository of Remex
on GitHub makes [its own list](#how-it-gets-to-the-editor) in the same way.

## Make a package

Put a file `remex.json` into the main folder:

```json
{
	"name": "Shout",
	"version": "1.0.0",
	"description": "Makes the selected text loud",
	"remex": "0.2.0"
}
```

`name` is also the name of the folder in `Packages/Shout/shout.lua` and
`require "Shout.util"`. `remex` is the oldest version of Remex that it works with,
and may be left out. Without the file a package has the name of its repository or
folder.

While you work on it, keep it in `Packages/Shout`: Remex runs plugins again
whenever you save them. Files and folders that begin with a dot are left out when
it is installed.

## The list

### In this repository

Official packages are in [`packages/native`](../packages/native), so that they
change together with the editor. The name of each, and of its folder, begins with
`Remex`, as there are packages for Sublime Text called `Git` and the like. The
editor does not show that part.

### Of others

Others keep their packages in their own repositories.
[`packages/external.json`](../packages/external.json) names them:

```json
[
	{
		"name": "Shout",
		"repo": "https://github.com/someone/remex-shout",
		"version": "1.0.0",
		"commit": "3f9c12a0c1d2e3f405162738495a6b7c8d9e0f1a"
	}
]
```

To add yours, or a new version of it, open a pull request that changes this file.
`name` and `version` are those in `remex.json`, which also needs a `description`.
`commit` is a whole commit that is part of a branch or tag. `folder` can name a
part of the repository.

Because of the commit, nothing gets to users that was not in a pull request.
Whoever reviews it reads the code of that commit, or what has changed since the
last one: what it does with files, programs and the network, and whether that is
what the description says. This finds mistakes and obvious tricks. It is no
guarantee.

### How it gets to the editor

`cargo run -p remex-store --example publish -- FOLDER` checks all packages, and
makes their archives and an index with checksums. It never runs their code. The
workflow [`packages.yml`](../.github/workflows/packages.yml) does this for every
pull request. On `main` it also puts the files into the release
[`packages`](https://github.com/BohaLash/remex/releases/tag/packages), where the
editor looks for the list and the archives. So a package can still be installed if
its repository is gone.
