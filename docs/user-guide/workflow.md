# The case workflow

An urbanMicroclimateFoam case is prepared and run by the same sequence of steps every time.
Cases spell the sequence out in shell scripts (`Allprepare`, `Allrun`, `Allclean`) that are
copied from case to case and edited by hand. umcfGui reads those scripts into a **workflow**:
the sequence with its few choices. It checks the workflow and can write the scripts again
for the case's OpenFOAM version.

## The pattern

**Prepare** (`Allprepare`), region by region:

| Region | Steps |
|---|---|
| Fluid or vegetation, meshed with snappyHexMesh | `surfaceFeatures` (once, for all regions); `blockMesh` from the region's variant `system/blockMeshDict.<r>`; `createPatch`; `snappyHexMesh -overwrite` from `system/snappyHexMeshDict.<r>`; move `constant/polyMesh` to `constant/<r>/polyMesh`. Case scripts copy the variants over `system/blockMeshDict`; the written scripts pass them with `-dict`. A region meshed from another's [background](#background) starts from a copy of what that region's `blockMesh` made instead of a `blockMesh` of its own |
| Solid, meshed with blockMesh | `blockMesh -region <r>` from `system/<r>/blockMeshDict` |
| Then, any region | `createPatch -region`, `changeDictionary -region`, `topoSet -region` (`setSet -batch` in OpenFOAM-8), and `setFields -region` after restoring the field it sets from its backup (`0/air.bckp/LAD`) |

**Run** (`Allrun`): decompose every region; copy the region dictionaries into each
processor directory; the radiation pre-processing of the vegetation region (`faceAgglomerate`,
`calcLAI` on the air, `viewFactorsGen`, `solarRayTracingGen`); the solver; reconstruct every
region.

**Clean** (`Allclean`): `cleanCase`, the region meshes, and the radiation pre-processing
outputs of a serial run.

## Reading a case's scripts

The scripts are read without running anything: commands, `for` loops over words, variables
set to words, `if` blocks (their steps may not run), `mpirun`/`srun`, `#SBATCH`/`#PBS`
lines, and the OpenFOAM `RunFunctions` and `CleanFunctions` helpers. A word that can't be known
without running the script (`$(…)`, a variable set from a command, a `cd` elsewhere) is kept
and marked; the check doesn't guess it.

Scripts are case files, read every time a case opens, so their reading is bounded: blocks
nested more than 32 deep are not read, a word longer than 64 KiB once expanded is cut there
and marked, and a script stops being read after a million commands (loops count each pass),
100 000 steps or 64 MiB of expanded words (each word counting 64 bytes more, so many empty
ones count too). Such a script gets a note, and is checked only as far as it was read.

Steps that don't fit the pattern are listed (`workflow.custom`), as are steps that fit but
aren't needed (`workflow.not-needed`, for example a serial `faceAgglomerate` before the
parallel one).

## Writing the scripts

The scripts umcfGui writes follow the pattern, with what each OpenFOAM version needs:

| | OpenFOAM-8 | OpenFOAM-12 |
|---|---|---|
| Sets in solid regions | `setSet -batch system/<r>/setset.batch` | `topoSet -region <r>` (`system/<r>/topoSetDict`): OpenFOAM-12 has no `setSet` |
| `faceAgglomerate` dictionary | `constant/<r>/viewFactorsDict` | `system/<r>/viewFactorsDict`, passed with `-dict` (on its own it reads `system/viewFactorsDict`) |
| `viewFactorsGen`, `solarRayTracingGen` | `constant/<r>/viewFactorsDict` | `system/<r>/viewFactorsDict` |

Also, in both versions:
- regions are decomposed and reconstructed one by one with `-region`, so OpenFOAM-12 needs no
  `regionSolvers` in `controlDict`;
- no process count is written into the scripts. OpenFOAM-12 parallel steps use
  `runParallel`, which takes it from `system/decomposeParDict`. OpenFOAM-8 decomposes each
  region by its own `system/<r>/decomposeParDict`, and a case may have no
  `system/decomposeParDict` (which `runParallel` always reads): there the count is read from
  the first region's and the steps call `mpirun` themselves;
- each step logs to `log.<application>.<region>` and overwrites its log (with `runApplication`
  a step whose log exists is otherwise skipped, silently);
- the scripts stop at the first step that fails;
- the region dictionaries are copied into each processor directory. urbanMicroclimateFoam
  built before June 2026 (solver commit `40f31d4`) looks for `vegetationProperties` and the
  like in `processor*/constant/<region>/`; without them it builds no vegetation model and
  stops at the first time step (*request for volScalarField Tl from objectRegistry air
  failed*). Later builds read them from `constant/`. The copies work with both;
- `Allclean` removes the files exactly, by name (no `F*`), and only the meshes `Allprepare`
  builds;
- names and paths are quoted for the shell when they need it. Since they come from the case,
  no script is written with a region, field or file name that isn't a plain name (`/`, `..`,
  a control character, a leading `-`) or a dictionary path outside the case. A region
  directory that is a symbolic link out of the case is not caught: the scripts' `rm` and `mv`
  would follow it.

A region [split](#split) from another's mesh by a cell zone is made with `-overwrite`, which
writes the parts into `constant/` in both versions, not into a time directory that depends on
the time step. OpenFOAM-8 reads a `-dict` given with `-region` below the region's own directory
(`system/air/topoSetDict` as `system/<r>/air/topoSetDict`), so its path goes up one there
(`system/../air/topoSetDict`).

A mesh built in `constant/polyMesh` keeps its steps in the order the case's script ran them
(`createPatch` before or after `snappyHexMesh`); a variant copied into `system/` or passed with
`-dict` is the same dictionary. A copy of `constant/polyMesh` into a `constant/polyMesh.*`
directory right after `blockMesh` is a kept [background](#background), and that copy put back
into `constant/polyMesh` for a later region is its `background` step, when the mesh it was kept
from is moved to its region with `mv` (as the generated scripts do). A region's mesh copied to
its region with `cp -r` instead of moved (as the tutorials do) isn't read as one yet. A copy
taken after `snappyHexMesh`, one no region is meshed from, one removed before it is used, one
whose mesh a later `blockMesh` (not `blockMesh -region`) replaces, a restore a later `blockMesh`
replaces, a restore whose mesh isn't moved to a region (or is removed first, or is moved to the
region it was kept from), a second copy into a directory still kept, or an `rm -rf` of such a
directory with no copy after it isn't one, and is listed. A region built again after a
background was kept from it, or after another was meshed from it, is listed too; the earlier
reading stays. One limit: the reader takes `constant/polyMesh/` and `constant/polyMesh/.` as the
same path, so a hand-written `cp -r constant/polyMesh/ <dir>/` into a directory made for it
(which puts the mesh one level down) reads as the generated `constant/polyMesh/.` would. A
region step with its own `-dict`, or a field restored without a `setFields` after it, doesn't
fit and is listed.

Run on the 3×3 test case (OpenFOAM-12, two processes), the written scripts mesh, pre-process
and run the case through to its first written time.

`workflow.scripts` writes them from the case's [workflow description](#the-workflow-description),
for its OpenFOAM version (the case's when it names none): every region's mesh and steps, the
radiation pre-processing and the solver as the description has them, and the dictionaries Allrun
copies into `processor*/` from the case. `case.save` writes them executable (on Linux and macOS;
Windows has no such flag, and the scripts run through WSL, a virtual machine or a remote
machine), after a backup of each one there in `.umcfgui/backup/`.

```sh
umcf-cli run --case path/to/case --cmd 'workflow.import={}' \
  --cmd 'workflow.scripts={"replace":true}' --cmd 'case.save={}'
```

- Scripts that are there and differ are written over only with `replace: true`; ones that are
  as the description has them already are left alone. A script that is a symbolic link isn't
  written over.
- `workflow.show` with `scripts: true` returns the three scripts without writing them (or why
  none can be written).
- The case's checks and `workflow.import` read them as written, before they are saved.
- A description with problems is refused (what can't be read would be left out of the
  scripts; `workflow.show` lists them), and so is a name that isn't safe in a script.

The `workflow` example of the `umcf-model` crate
(`cargo run -p umcf-model --example workflow -- <case> [--write]`) still writes them from the
case's own scripts, read as above, without a description.

## Writing the dictionaries

`workflow.dictionaries` writes, from the [workflow description](#the-workflow-description) and
for its OpenFOAM version, the dictionaries the scripts' steps read that carry only names and
types. So far those are each region's `system/<region>/changeDictionaryDict`, for a region whose
steps run `changeDictionary`, the `createPatchDict`s ([below](#the-createpatchdicts)) and the
files that make the cell zones, `topoSetDict`s and OpenFOAM-8's `setSet` batches
([below](#the-cell-zones)), and the radiation region's `viewFactorsDict`
([below](#the-view-factors)). It also gives the fields an entry for each described patch that
has none ([below](#the-fields)). The materials' `buildingMaterials` entries of
[gaps](../gaps.md) row 4 follow. The `changeDictionaryDict` types the
patches by their roles and points them at their partners, as the
[coupling rules](../case-requirements.md#coupling-rules) say:

| Patch | OpenFOAM-12 | OpenFOAM-8 |
|---|---|---|
| a wall with a partner (`ground`, `coupled`, `interior`, `bottom`) | `mappedWall`, `neighbourRegion`, `neighbourPatch` | `mappedWall`, `sampleMode nearestPatchFace`, `sampleRegion`, `samplePatch` |
| an open side with a partner (`inlet`, `outlet`, `side`, `top`, `sky`: the vegetation region's sides and top) | `mapped`, the same | `mappedPatch`, the same |
| the vegetation region's `canopy` | `mappedInternal`, `neighbourRegion` the air, `offsetMode normal; distance 0;` | `mappedWall`, `sampleMode nearestCell`, `sampleRegion` the air |

- Every mapped patch has `offsetMode uniform; offset (0 0 0);`. A fluid's patch and a solid's
  are paired by the nearest face (`method nearest` in OpenFOAM-12), as the 3×3 cases do; a
  vegetation patch and its air twin, made from the same mesh, take no `method`. The air the
  canopy maps to is the fluid region the vegetation's other patches are coupled to, else the
  radiation's `lai` region, else the only fluid region.
- Patches without a partner (and not the canopy) aren't in it: the mesh's steps type them.
  `changeDictionary` adds keys to a patch rather than replacing it, so keys the mesh already
  had stay (a vegetation region split from the air keeps the air patches' `neighbourPatch` on
  its `mappedInternal` patches, which OpenFOAM-12 doesn't read).
- Refused, writing none: a description with problems, a patch with a partner but no role (which
  can't tell a wall from an open side: `workflow.patch` gives it one), a partner region the
  description doesn't have, a canopy with a partner or with no air to map to, a region, patch
  or partner name that isn't a plain OpenFOAM word (the names are written unquoted), and a
  region's name that can't be a directory on every system (`.`, `..`, a `:`, a `.` at its end,
  a name Windows keeps for a device), as `system/<region>` is one.
- Generated, with a checksum: one umcfGui wrote and nobody changed since is written over as the
  description changes. One edited by hand or not written by umcfGui is written over only with
  `replace: true`; `case.save` keeps it in `.umcfgui/backup/` and `edit.undo` takes the write
  back; after a save, saving again brings back a file the save wrote over, but a dictionary the save created stays on disk (`case.save` removes no file:
  delete it by hand). A run that writes nothing adds no step to the history and leaves what can
  be redone (the journal keeps it, for a case it would change). One that doesn't load (or a directory there), a symbolic link and one that is the same
  file as another dictionary aren't written over, and nothing is written then. `region` writes
  one region's only; a region with coupled patches whose steps don't run `changeDictionary` is
  noted.
- The case check (`workflow.change-dictionary`) says when one is missing, doesn't load, was
  written by umcfGui otherwise than it writes now (other roles or partners, another OpenFOAM
  version, or an older umcfGui), or is the case's own and differs where the coupling needs it,
  by the keys the version reads. `changeDictionary` merges each patch's block into the patch
  the mesh has, so a key the block leaves out keeps the mesh's value, which isn't known before
  the mesh is made: only the keys given are compared, and a region or patch the version reads
  that is left out is said to be unconfirmed (the mesh's is kept), in OpenFOAM-8 unless
  OpenFOAM-12's key stands in its place (said to be unread). A patch's block with a `~key`,
  which takes the key out of the mesh's patch, isn't compared (said so), as what OpenFOAM reads
  then isn't known.
  - a patch's type, or the region and patch it maps to: OpenFOAM-8 only `sampleRegion` and
    `samplePatch` (`neighbourRegion` or `neighbourPatch` in their place is said to be unread),
    OpenFOAM-12 `neighbourRegion` and `neighbourPatch` where given, else the older two (it
    reads the newer first, and the mesh's patch keeps a newer one it has, so an older one
    alone, the description's or not, is said to be unconfirmed).
    OpenFOAM-12's `mappedInternal` reads no patch. OpenFOAM-8 stops on a patch (other than
    `none`) in a mode that samples none (`nearestCell`, `nearestOnlyCell`, `nearestFace`),
    with a `coupleGroup` too; without a mode given, the patch isn't compared. With a
    `coupleGroup`, OpenFOAM-8 takes the region and patch given over the group's only when both
    are (in `nearestCell` and `nearestOnlyCell` the region alone; `nearestFace` asks the group
    for a patch not given, refused), compared then, and
    OpenFOAM-12 stops on a group given with either; a partner named by the group alone isn't
    compared. OpenFOAM-12's `samePatch` (a switch: `true`, `yes`, `on` and the like, or a
    number other than 0) names the patch of the same name: refused with a patch named too (the
    patch not compared then). Alone it is compared, and where it is the description's, said to
    be unconfirmed: OpenFOAM-12 refuses it beside a `neighbourPatch`, which it writes on a
    mapped patch and the mesh's patch keeps. A name that isn't a word (empty, `""`, or a
    dictionary) is said to be refused, for the keys the version reads, a group's too, and so
    are a type that is a dictionary and a `samePatch` that isn't a switch (quoted, too; the
    patch not compared then);
  - a sample mode OpenFOAM-8 hasn't, or one sampling no patch where the description's samples
    one (or the other way round); an OpenFOAM-12 `method` (or `sampleMode`, its older name)
    OpenFOAM-12 hasn't. Another method or mode, the offsets and a value given by a macro or
    directive (`$solid`, `#calc`) aren't compared, nor, with an OpenFOAM-8 `sampleMode` from
    one, the `samplePatch`;
  - a patch it changes that the description doesn't map, and a value in `boundary`, which
    `changeDictionary` adds to the mesh's `boundary` file, and a `~patch` there (quoted or
    not), on which `changeDictionary` stops where the mesh has the patch, as it can't take one
    out (with a block for the patch after it, the block is written in the patch's place
    without its faces; neither is compared).

  The case's own that maps them as the description does is fine, its other settings its own.
  It isn't checked while the description doesn't read whole. A patch mapped only through a
  pattern (`"air_to_.*"`) or a group in the case's own is said not to be there; keys a patch's
  block brings in (`$common;`, `#include`) aren't seen, and of a patch given twice only the
  last is read (OpenFOAM merges them).

```sh
umcf-cli run --case path/to/case --cmd 'workflow.import={}' \
  --cmd 'workflow.dictionaries={}' --cmd 'case.save={}'
```

With a dictionary there edited by hand, or the case's own, that isn't what it writes, the
command names it and writes none; `{"replace":true}` writes them from the description (`case.save` keeps a backup of each).

### The createPatchDicts

A patch `createPatch` makes of others has their names in its `from`
([the description](#the-workflow-description)): blockMesh's own `defaultFaces` made into the
buildings' walls (the 3×3 cases' `buildings` and their solids' `sides`, the street canyons'
`buildings`), or the patch `splitMeshRegions` leaves on the vegetation region made into its
canopy (`"region1_to_.*"`, a pattern). `workflow.dictionaries` writes, for each, the
`createPatchDict` its `createPatch` reads:

- `system/<region>/createPatchDict` for a region whose steps run `createPatch` (`createPatch
  -region`, after the mesh);
- `system/createPatchDict` for the regions whose mesh runs `createPatch` in `constant/polyMesh`
  (`mesh ( blockMesh … createPatch … )`, the 3×3 cases' air and vegetation): one dictionary for
  them all, so they must make the same patches, in the same order (any two may take the same
  faces: a source both name, a pattern, or a name that is a patch group, which OpenFOAM takes a
  name no patch has for).

The patches are written in the order the region lists them, which is `createPatch`'s: a face two
patches' sources take goes to the last. Each patch is `{ name …; patchInfo { type …; } constructFrom patches; patches ( … ); }`, its
sources as the description has them: a bare name one patch, a quoted one a pattern, as
`createPatch` reads them (`"region.1"` is a regular expression, `region.1` a name). Its type is the
patch's own `type` where it has one, else `wall` for a wall's role (`ground`, `coupled`,
`interior`, `bottom`), the canopy and every solid's patch, else `patch`; `changeDictionary` makes
a coupled one and the canopy mapped after. `pointSync false;` is written for OpenFOAM-8, which
stops without it (OpenFOAM-12 doesn't read it). A region whose steps run `createPatch` with no
patch to make gets an empty list. Refused, writing none: a patch made by `createPatch` with
neither a role nor a type, one in a region whose mesh and steps run no `createPatch`, a region
whose mesh and steps both run it with patches to make (which makes them isn't told), regions
meshed in `constant/polyMesh` that make different patches (or in another order), a patch name that isn't a plain
OpenFOAM word, and a region's name that can't be a directory on every system. Generated, written
over and kept as the `changeDictionaryDict`s are (`replace`, `region`: that region's, and the
shared one when its mesh runs `createPatch`; a problem in another region's doesn't stop it,
unless the two share `system/createPatchDict`). The case's own that holds what the description
can't (a patch it doesn't make or makes in two items, one made of a face set or of sources it
can't hold, an entry of `patchInfo` besides its `type`, such as a cyclic's `neighbourPatch`, or
another key of the item, a key given twice in an item or its `patchInfo` (OpenFOAM merges them),
a value given by a macro or directive (in its `FoamFile` header too), a `patches` list that can't be
read whole, another entry at its top or in its `FoamFile` header, OpenFOAM-8's `pointSync` that isn't off) isn't written over,
even with `replace`: it is left as it is and noted, naming what would be lost, for
`workflow.patch` to give the patches their `from` and `type`, or for the file to be mended by
hand; the other dictionaries are written.

The case check (`workflow.create-patch`) says when one is missing, doesn't load, was written by
umcfGui otherwise than it writes now, or is the case's own and makes the patches otherwise: a
patch not made there, made of a set or of other patches (or of both, in two items), of another type or of none, one made
there that the description doesn't make, an item without a name or a `constructFrom` (`createPatch` stops), two made in the other order, or one given again around another
(`createPatch` gives a face to the last patch that takes it, and any two may take the same faces), the `patches` list or OpenFOAM-8's
`pointSync` missing, which `createPatch` stops without, a `pointSync` that isn't a switch, and a
`patches` list whose count isn't its items'; and the case's own that shows no difference but
holds what it can't (as above). The sources are compared as `createPatch` takes them, their
union in any order (of both items, for a patch given twice); a name or type quoted or not is the same, and so is a source quoted that OpenFOAM
doesn't take for a pattern (`"defaultFaces"`: one without `. * + ? ( ) | [ ]` or a character a
word can't hold, and not read otherwise bare: `"123"` isn't `123`, a number); what a macro or directive gives isn't compared (an item holding one is
compared by its name only). Where the case's own makes
what the description can't hold, it says to give the patches their `from` with `workflow.patch`
rather than to write it over. When the dictionaries can't be written from the description, it
says why.

On the three 3×3 cases (OpenFOAM-8 and -12) the dictionaries written from the imported
description map every patch as the cases' own do, and make the same patches of the same ones.
On the street canyon with vegetation (`streetCanyon_CFDHAM_veg`), `Allprepare` run with the
generated dictionaries makes the same meshes as with the tutorial's own: byte for byte in
OpenFOAM-8; in OpenFOAM-12 byte for byte with the generated `createPatchDict`s, and with the
generated `changeDictionaryDict`s with `method nearest` added to the air's and solids' pairs,
after which `Allrun` gives the same fields.

### The cell zones

A region's cell zones are in its `zones` ([the description](#the-workflow-description)), in the
order they are made: a solid's material zones (each material is built of the cell zone of its
name) and the air's tree zone. Each is a box or a closed surface:

```c++
zones
{
    soil            { min ( -1000 -1000 -10 ); max ( 1000 1000 -0.1 ); }
    trees           { surface air_to_vegetation.stl; outside ( ( 10 10 50 ) ); }
}
```

A box's zone is the cells whose centres are in it (`boxToCell`, on its sides too); a surface's,
the cells inside it and those it cuts (`surfaceToCell` with `includeCut true`, `includeInside
true`, `includeOutside false`, `nearDistance -1` and `curvature -100`, as the reference cases
have it), inside being the side away from the `outside` points. The surface is a file of
`constant/triSurface`. `workflow.zone` (*Describe a cell zone*) adds one (last), changes one (what
isn't given of the same kind is kept: a box's other corner, a surface's file or outside points;
given a box and a surface, one of them the zone as described, the other replaces it), or takes one
out (`remove: true`, naming a region split by it):

```sh
umcf-cli run --case path/to/case \
  --cmd 'workflow.zone={"region":"street","zone":"soil","min":[-1000,-1000,-10],"max":[1000,1000,-0.1]}' \
  --cmd 'workflow.zone={"region":"air","zone":"trees","surface":"air_to_vegetation.stl","outside":[10,10,50]}' \
  --cmd 'case.save={}'
```

`workflow.dictionaries` writes the file each region's steps read for its zones, each zone a
`cellSet` and its `cellZoneSet` (`setToCellZone`):

- `system/<region>/topoSetDict` for a region whose steps run `topoSet`;
- in OpenFOAM-8, the batch file of a region whose steps run `setSet` (`setSet "system/street/setset.batch"`),
  a `cellSet … new boxToCell (min)(max)` line (or `surfaceToCell "<file>" (<points>) true true
  false -1 -100`) and its `cellZoneSet … new setToCellZone …` line each, the header as `#`
  comments (`setSet` reads what is before a `#`); OpenFOAM-12 has no `setSet`, so its scripts
  run `topoSet` and read the region's `topoSetDict`;
- the `topoSetDict` a [split](#split) region's `topoSet -dict` reads (`system/<of>/topoSetDict`
  unless the split names another), with the split's zone only (`splitMeshRegions -cellZones`
  splits off every zone the file makes): the street canyon's vegetation is the air without its
  `trees`, the same file the air's own `topoSet` reads, as the air makes no other zone. One the
  region's own steps read while it has other zones is refused: give the split a file of its own
  (`mesh.split`, `dict`). A split whose zone isn't known gets none.

Refused, writing none: a split from a region the description doesn't have, a zone that isn't right (a name that isn't a plain word, a box whose
min is above its max on an axis, a surface that isn't a file of `constant/triSurface`, no
outside point), one file read for the zones of two regions that differ, or as a batch and as
a `topoSetDict` (with `region`, only a problem of a file that region's steps or split read, or
that its zones or a split from it make); and, whatever region is asked for, a zone file of any region on the path of
another dictionary a step reads (`setSet "system/street/changeDictionaryDict"`, also through a
linked directory or file), and two zone files
that are one file through a linked directory or file (`system/air/setset.batch` and
`system/street/setset.batch` with `system/street` a link to `air`), and a zone file that is a
link to a file not there yet, when it would write that one or make any new file (the link
may come to point at another region's once written). Generated, written over and kept as the other dictionaries are (`replace`;
`region`: that region's, and the file a split from it, or the split it is, reads); a file
(the case's own, or umcfGui's with a comment added) that makes just the zones described, in their order, is as described already: it isn't written
over (its layout and comments stay), as after `workflow.import`. A `topoSetDict` of a header
alone, which `topoSet` stops on, is written as one by hand is, with `replace`. Left as it is,
even with `replace`, and noted: the case's own that holds what the zones can't say (another
action, source or option, a `cellSet` not followed by its zone, a zone made twice, a key given
twice, a macro or directive, another entry at its top or in its `FoamFile` header, a line of a
batch that isn't one of the two or holds more, a line after `quit`, which `setSet` doesn't run); also forms OpenFOAM-12 reads but umcfGui doesn't
write: a source's keys outside `sourceInfo`, `cellSet` for `set`, `boxes`, a switch as `1` or
`0`), the case's own that makes zones the region doesn't
describe (a description written before it had zones, or one with some of them: written over, they
would be lost; `workflow.zone` describes them, or `workflow.import` with `replace` reads them all),
a file umcfGui doesn't read (too large, not text, a directory, unreadable, or past what the case
keeps of such files; where the case has more files than umcfGui lists or a directory couldn't be listed, one the
disk has), and one it
wouldn't read back,
which it doesn't write either (one not directly in `system/` or a region's `system/<region>/`
of the case's regions, a name starting with `.` or ending with `~` or `.gz`,
or a path that isn't inside the case; a leading `./` and a doubled `/`, as in
`setSet -batch ./system/street/setset.batch`, are taken away), and another file umcfGui writes at
that path (a `blockMeshDict` named as a split's `dict`). A split's own file making zones besides
the split's is left too (`splitMeshRegions` would split them off). The region's own steps make
all its zones, the one a split takes out with a file of its own too (its `setFields` may set the
leaf area density in it); the import adds a zone it reads from a split's own file to the region.
A zone no file makes (of a region whose steps make none, but for the zones splits from it take
out) is noted, and so is a split by a zone the region it is split from doesn't describe (a
description from before zones, one whose zone was taken out, or a split's file the import couldn't
read): the file the split reads isn't written, for the region's own step either, as without the
zone the split would fail; the other files are.

The case check (`workflow.topo-set`) says when one is missing or isn't read, was written by
umcfGui otherwise than it writes now, or is the case's own and makes the zones otherwise (a zone
missing, not described, made of other cells, or in another order), holds what the zones can't
say, or makes zones the region doesn't describe (a split's own file: besides the split's); one it
wouldn't read back, or another file umcfGui writes, or one not read and not known to be there (where
the case has more files than umcfGui lists, or a directory couldn't be listed); a zone no file makes, and a split by a zone the
region it is split from doesn't describe. `workflow.import` reads the zones from these files
(a batch as `setSet` reads it, to its first `quit`; in a case ported to OpenFOAM-12 without the
`topoSetDict`, or with one that doesn't load as a dictionary, the batch its scripts still give), a region whose steps make none from the files
the splits from it read, their zones together; a file the zones can't say whole is noted, and its region gets none.

On the eight street canyons (OpenFOAM-8 and -12) and the three 3×3 cases, the zones read from
each of the 32 files are written back as they were. On the street canyon with vegetation,
`Allprepare` run with the generated files (OpenFOAM-8's three batches and the air's
`topoSetDict`, which the vegetation's split reads too; OpenFOAM-12's four `topoSetDict`s) makes
the same meshes, cell zones included, byte for byte in both versions.

### The view factors

`faceAgglomerate` coarsens each patch of the radiation region before `viewFactorsGen` computes
the view factors between the coarse faces, as the region's `viewFactorsDict` says: a
dictionary per patch with `nFacesInCoarsestLevel` (the faces left at the coarsest level) and
`featureAngle` (in degrees; 0 when it isn't there). A patch without an entry, of its own or by pattern, isn't coarsened at
all, which makes `viewFactorsGen` and the run slow and large (`case.view-factors`, in
[the checks](checks.md)). `workflow.dictionaries` writes it where OpenFOAM reads it:

| | OpenFOAM-8 | OpenFOAM-12 |
|---|---|---|
| `viewFactorsDict` | `constant/<radiation region>/` (`faceAgglomerate`, `viewFactorsGen` and `solarRayTracingGen`) | `system/<radiation region>/` (`viewFactorsGen`, `solarRayTracingGen`, and `faceAgglomerate` through the `-dict` the scripts give it) |

Each patch of the radiation region gets its `viewFactors` from the description
(`workflow.patch`), else the numbers the street canyon tutorial gives its role:

| role | `nFacesInCoarsestLevel` | `featureAngle` |
|---|---|---|
| `coupled` (a wall facing a solid) | 1000 | 10 |
| `top` | 20 | 10 |
| `inlet`, `outlet`, `side`, `sky`, `canopy` | 10 | 10 |
| `ground`, `interior`, `bottom`, none | 50 | 10 |

A missing file, or one umcfGui wrote and nobody edited since, is written whole, with the
tutorial's other entries (`writeFacesAgglomeration true`, `writeViewFactorMatrix true`,
`debug 1`, `dumpRays false`, `maxDynListLength 10000000`), and `skyPosVector`, which
`solarRayTracingGen` needs: straight up, against the gravity of the radiation region (else of a
fluid region, else `constant/g`; `(0 1 0)` for the street canyons' `g (0 -9.81 0)`, `(0 0 1)`
when none reads).

The case's own file is edited in place instead, with or without `replace` (which doesn't apply
to it): each described patch's two numbers set, everything else kept (comments, the other
entries, a patch's other keys such as `mergeLevels`). It is left as it is, noted, when that
would lose something or set numbers OpenFOAM doesn't read: a patch's entry that isn't a
dictionary, holds a number that isn't plain (a macro `$n`, units `10 [deg]`, `#calc`) or holds a macro or directive itself
(`$defaults;`); a patch with two entries (OpenFOAM merges or replaces them) or a number twice in its entry;
a patch whose entry is a pattern (`"roof.1"`, which matches `roofX1` too); a macro or directive at the top
(`#include`, `#remove`), which may give or change any patch's entry; and a patch without an
entry of its own when an entry by pattern (`"air_to_.*"`) may give it one, which one of its own
would override. A radiation region not described, or without patches yet (the case isn't
meshed), is noted and gets none.

`workflow.import` reads each patch's numbers from the case's file; a patch with no plain entry
of its own (one by pattern only, or with a macro in it) is noted and gets its role's. Writing it
again therefore changes nothing for the patches read; a patch noted gets an entry of its own
with its role's numbers, unless the file is one `workflow.dictionaries` leaves as it is (above:
a pattern that may give it one, a macro in its entry or at the top, two entries, …). On the street
canyons (both versions) and the three 3×3 cases every patch is read and nothing changes. The street canyons have no mesh, so their description lists only the patches their
scripts name: editing in place keeps the entries of the others.

In OpenFOAM-12 `faceAgglomerate` reads the file its `-dict` names: the scripts umcfGui writes
give it the region's; a case's own script that gives it another file, or none
(`system/viewFactorsDict`), coarsens by that one instead.

### The fields

`workflow.dictionaries` also gives each described region's field files an entry for each
described patch that has none, of its own or of a group it is in (`wall`). The fields are
edited in place, never written over: a hand edit stays, and every byte the entries don't add
is kept. It edits:

- the region's fields in `0.orig/<region>/` when that directory is there (the scripts copy it
  to the start time), else the start time's (`0/<region>/`);
- the `<region>.bckp/` directory beside them, which some cases' scripts copy in after meshing
  (the trees' `0/air.bckp/LAD`, the vegetation region's `0/vegetation.bckp/`).

A file without `boundaryField` (a table such as `Tambient` or `T_room.dat`) isn't touched.

Each patch without an entry gets the entry of another patch with the same role in the same file,
copied on the line after it. The case's own values and choices therefore carry over: a new
building wall takes the coupled condition, table and initial value the other walls have. When
the file has no patch of that role, the patch gets its role's entry instead. That entry is the
one the street canyons and the 3×3 cases give the role, with `$internalField` for its values,
for the fields below only: a fluid's `U`, `p`, `p_rgh`, `T`, `w`, `k`, `epsilon`, `nut`, `alphat`
and `gcr`, a solid's `Ts`, `pc` and `ws`. Any other field (`phi`, `qr`, a model's own) gets none
from its role:

| region | role | field: entry |
|---|---|---|
| fluid | `inlet` | `p`: `calculated` (the others: none) |
| fluid | `side`, `top` | `slip` (`p`: `calculated`) |
| fluid | `outlet` | `U`: `inletOutlet` with `inletValue uniform (0 0 0)`; `T`, `w`: `inletOutlet`; `p_rgh`, `gcr`: `fixedValue`; `k`, `epsilon`: `zeroGradient`; `p`, `nut`, `alphat`: `calculated` |
| fluid | `ground`, `coupled` | `U`: `fixedValue uniform (0 0 0)`; `k`: `kqRWallFunction`; `epsilon`: `epsilonWallFunction`; `nut`: `nutkWallFunction`; `alphat`: `compressible::alphatWallFunction` (`Prt 0.85`); `p`: `calculated`; `p_rgh`: `fixedFluxPressure`; `gcr`: `fixedValue`; `T`, `w`: `zeroGradient` on the ground, the CFDHAM coupled conditions on a coupled wall |
| solid | `side`, `top`, `bottom` | `Ts`, `pc`, `ws`: `zeroGradient` |
| solid | `interior` | `pc`, `ws`: `zeroGradient` (`Ts`: none) |
| solid | `coupled` | `Ts`: `compressible::CFDHAMsolidTemperatureCoupledMixed` (`qrNbr qr; qsNbr qs;`); `pc`: `compressible::CFDHAMsolidMoistureCoupledImpermeable`; `ws`: `zeroGradient` |

A patch's type counts too: its mesh's, else its description's `type`, else its role's (a wall's
role a `wall`, as `createPatch` makes it). An entry is copied only between patches that take the
same kind of condition (a wall's, a plain patch's), and a role's entry is given only to a wall or
a plain patch. A constraint type takes its own condition, `{ type symmetryPlane; }` and the like,
and an `empty` patch none (OpenFOAM gives it one). A patch not meshed yet whose type is a wall's
is in the group `wall`, so an entry `wall` covers it. A coupled condition (the CFDHAM ones, but `…TransferCoeffInterior`, and the coupled
temperatures `compressible::turbulentTemperatureCoupledBaffleMixed`,
`compressible::turbulentTemperatureRadCoupledMixed` and `coupledTemperature`), and a condition
that reads the faces a mapped patch maps its own to and stops on any other (`mapped`,
`mappedFixedInternalValue`, `mappedFlowRate`, `mappedFlowRateVelocity`, `mappedVelocityFlux`,
`movingMappedWallVelocity`: a recycling inlet's, say; not
`mappedField` or `mappedValue`, which may carry a map of their own, nor the vegetation's
`mappedLeafTemperature` on a `mappedInternal` patch) is given, copied or as its role's, only to a mapped patch (`mappedWall`, …) or one with a partner,
which the workflow's `changeDictionaryDict` makes mapped when the region's steps run
`changeDictionary`; a wall function (`nutkWallFunction`,
…) only to a wall. The patch it is copied from is the first of its role, in the description's
order, whose entry can be copied and fits it by these rules; only when none fits is it noted.

A patch gets no entry, and is named in the notes to be given one by hand (with `bc.set` in the
start time's fields; in `0.orig` or a `.bckp` file by editing it), when:

- it has no role (`workflow.patch` gives it one);
- its name isn't a plain word (written quoted, OpenFOAM would read it as a pattern);
- its type pairs its faces with others' (`cyclic`, `processor`, …);
- the entry it would get is a coupled condition and it is neither mapped nor has a partner
  (`workflow.patch` gives it one) in a region whose steps run `changeDictionary`, or a wall function and it isn't a wall;
- its role's entry, or the entry of each other patch of its role that could be copied, takes
  `$internalField`, and the field's `internalField` isn't uniform (a value per cell, after
  `mapFields`, `setFields` or a run), which no patch can take;
  an `internalField` given as a `$macro` counts as what it names at the top of the file, and
  as not uniform when it names nothing there; one the file doesn't give, which an `#include`
  or a `$macro` at the top may bring, as not uniform too (the `workflow.fields` check, which doesn't follow
  it, takes it as not uniform and may name a patch for you that the command still gives one);
- its role has no entry above for that field and no other patch of its role has one: an inlet's
  profile, the radiation's `qr` and `qs` (their emissivity and albedo belong to the surface), a
  solid's room side (`Ts`), and the vegetation region's mapped fields;
- the other patches of its role have entries of their own data. That is a
  `timeVaryingMapped…` condition, which reads `constant/boundaryData/<patch>/` (mesoscale model
  data, for instance) unless its `dataDir` names another directory; or an entry that names the
  patch itself, such as a file of its own; or one holding data lists of one value per face. A
  copy would read another patch's data, and a template would replace the forcing the case
  relies on, so the patch needs its own. An entry that isn't a dictionary (`ground $wallT;`,
  which may name one elsewhere in the file), one without a `type` of its own (`{ $sideDefaults; }`,
  `type $wallT;`)
  or a patch given two entries (which OpenFOAM
  merges) isn't copied either: the copy might not be what OpenFOAM reads.

A file with an entry by pattern (any quoted key, `"air_to_.*"`), an `#include` or a `$macro` in
its `boundaryField`, or whose `boundaryField` itself comes from one (an `#include` or a `$macro`
at the top that brings `internalField` as well counts, in a file whose header names a field
class), is left as it is for every
patch without an entry, whether or not the pattern covers it, and they are noted, as an entry of
its own would override them. On the three
3×3 cases every described patch already has an entry and nothing is added. Taking each entry away
in turn, a copy from another patch of its role always has its type. Where a role's entry is used
instead, three differ from the case's own: the top's fixed temperature, the ground's
`nutkAtmRoughWallFunction` (which needs the case's `z0`) and the street's fixed bottom
temperature. Those are the case's choices, which a patch with a sibling of its role copies.

Backups (`T.orig`, `T~`, compressed or not), hidden files, and a compressed file beside a plain one of the same
name are passed over, as the start time's fields are read. A file that can't be read or edited
(too large, or too large once given its entries; not a dictionary this reads; the same file as
one already given its entries, through a linked directory or a link of another name) is noted;
the others are still given their entries. A file too large to be read is taken for a field, and noted, only when it is
compressed or names `boundaryField` in its first 64 KiB; another is passed over as a table, so a
plain field that large whose `boundaryField` comes later isn't noted. A case opened without its
fields (`case.open` with `fields` false) gets none.

The `workflow.fields` check ([the checks](checks.md)) names the described patches the start
time's fields have no entry for, and what `workflow.dictionaries` gives each, and, in a meshed
region, entries of patches neither described nor in the mesh (OpenFOAM passes them over; they
are named, not taken out).

## The workflow description

The workflow is also kept in the case itself, as `system/umcfWorkflow`: an OpenFOAM-style
dictionary that names each region with its kind, how its mesh is built and the steps after it,
each patch with its role and partner, the radiation pre-processing and the solver. It is the
first piece of [the common workflow](../common-workflow.md): the scripts are written from it
(`workflow.scripts`, [above](#writing-the-scripts)), and so are the dictionaries that only carry
names and types (`workflow.dictionaries`, [above](#writing-the-dictionaries); so far each
region's `changeDictionaryDict`, the `createPatchDict`s, the files that make the cell zones,
the radiation region's `viewFactorsDict`, and the fields' entries for the described patches).

```c++
version     12;

regions
{
    air
    {
        kind        fluid;
        mesh        ( blockMesh "system/blockMeshDict.air" createPatch snappyHexMesh "system/snappyHexMeshDict.air" );
        steps       ( changeDictionary topoSet setFields ( ( "0/air.bckp/LAD" LAD ) ) );
        patches
        {
            west            { role inlet; }
            street          { role coupled; partner ( street street ); }
        }
    }
    street
    {
        kind        solid;
        mesh        blocks;
        steps       ( createPatch changeDictionary topoSet );
        patches
        {
            street          { role coupled; partner ( air street ); }
            interior        { role interior; }
        }
        materials
        {
            soil            { model Soil; }
            brick           { model Hamstad5Brick; }
        }
        zones
        {
            soil            { min ( -1000 -1000 -10 ); max ( 1000 1000 -0.1 ); }
            brick           { min ( -1000 -1000 -0.1 ); max ( 1000 1000 10 ); }
        }
    }
}

features    no;
radiation   { region vegetation; lai air; viewFactors yes; solarRayTracing yes; }
components  ( grass temperatureLimit );
solver      urbanMicroclimateFoam;
reconstruct yes;

settings
{
    deltaT           1800;
    turbulence       realizableKE;
    temperatureLimit ( 283.15 370.15 );
}
```

| Key | What |
|---|---|
| `version` | `8` or `12`: the OpenFOAM version the scripts are for |
| `profile` | written by an earlier `case.new`: read and left out (there is [one configuration](new-case.md#the-configuration)) |
| `kind` | `fluid`, `solid` or `vegetation` |
| `mesh` | `blocks` (`blockMesh -region`), the steps that build it in `constant/polyMesh` before it is moved to the region (`blockMesh`, `createPatch`, `snappyHexMesh`, each meshing step with its dictionary when it isn't the default one; or, first instead of `blockMesh`, `background <region>`: another region's [background](#background)), or `{ from split; of air; zone trees; }`: [split](#split) from another region's mesh by a cell zone |
| `blocks` | the grid of blocks the region's `blockMeshDict` is written from ([below](#blocks)) |
| `box` | the box around the STL surfaces its blocks are made from ([below](#box)) |
| `snappy` | the STL surfaces snappyHexMesh makes its mesh with, refinement boxes and the inside point ([below](#snappy)) |
| `steps` | after the mesh: `createPatch`, `changeDictionary`, `topoSet` (or `setSet "batch"` in OpenFOAM-8), `setFields` with the fields it restores from their backups first |
| `role` | `inlet`, `outlet`, `side`, `top`, `ground`, `coupled`, `canopy`, `interior`, `bottom`, `sky` |
| `partner` | the region and patch a coupled patch is mapped to |
| `from` | the patches `createPatch` makes the patch of, as its dictionary has them: a bare name one patch (`( defaultFaces )`), a quoted one a pattern (`( "region1_to_.*" )`), without quotes, backslashes, braces or spaces inside and a pattern OpenFOAM compiles; in the [`createPatchDict`](#the-createpatchdicts) its region's mesh or steps read. A patch another of its region is made of (by name) isn't renamed with `workflow.patch` (refused: change the `from` first) |
| `type` | the type `createPatch` makes it of, over the one its role gives (`wall` for a plain wall without a partner, as the street canyons' `buildings`); read only with `from`; not a mapped type, which `changeDictionary` gives from the role and partner. |
| `viewFactors` | a patch of the radiation region: how `faceAgglomerate` coarsens it, `{ nFacesInCoarsestLevel 1000; featureAngle 10; }` (a whole number from 1, degrees, 0 when left out), written into the region's [`viewFactorsDict`](#the-view-factors); without it, its role's. On another region's patch (radiation moved or taken out) it is kept but not read, and the case check `workflow.view-factors` says so. `workflow.patch` sets the numbers in one laid out by hand, its comments kept, and refuses one that holds what setting it would lose (another key such as `mergeLevels`, a key given twice, a macro or directive in it or for it); `null` takes the whole entry away |
| `materials` | a solid region's materials, in the order of its `buildingMaterials`: each the name of the cell zone built of it, with its `model` (`buildingMaterialModel`); the coefficients stay in the region's `transportProperties` |
| `zones` | the region's [cell zones](#the-cell-zones), in the order they are made: each a box (`min`, `max`) or a closed surface of `constant/triSurface` with the points outside it (`surface`, `outside`), written into the `topoSetDict` (or `setSet` batch) its steps read, and the one a split from it reads |
| `radiation` | the region the view factors and solar ray tracing are computed on, and the one `calcLAI` runs on |
| `settings` | the [settings](#settings) the case chose; one that isn't there is the default |
| `components` | the [components](new-case.md#components) the regions don't tell: `grass`, `temperatureLimit`, `blending` |

`workflow.import` writes it from the case: the scripts read as above, the region kinds, the
components its files switch on (a fluid's `grassProperties` whose `grassModel` isn't `none` and whose `grass` isn't off, a `limitTemperature` entry in a
fluid's file the solver reads it from ([below](#components)), `blending` on in `controlDict`),
the [settings](#settings) its files have, each patch's role, and each solid's materials as its `constant/<region>/transportProperties`
lists them (a material or its model given by a macro or a directive is noted and left out, and
a name listed more than once keeps its first entry). Coupled patches and their partners come from the mesh
(`neighbourRegion`/`neighbourPatch`, or `sampleRegion`/`samplePatch` in OpenFOAM-8); the canopy
is the vegetation patch that maps to the air's cells; the air's inlet, outlet and sides come
from the patch's own velocity condition, not one given by a group or a pattern
(`atmBoundaryLayerInletVelocity`, `inletOutlet`, `slip`); `top`, `ground`, `interior`, `bottom`
and `sides` from their names; the vegetation region's patches
take their air twin's role, the open sides and the top becoming `sky` (one mapped to its twin
whose role isn't told, as the tutorials' empty `buildings`, is `coupled` when it is a
`mappedWall` and `sky` when it is `mapped` or `mappedPatch`). What it can't tell is
listed and left without a role. Each region's [blocks](#blocks) are read from the
`blockMeshDict` its mesh reads, when that is a grid of blocks, and its [snappy](#snappy) entry
from the `snappyHexMeshDict` its `snappyHexMesh` step reads; the import writes nothing but the
description. On the 3×3 test case every patch gets its role. A region
[split](#split) from another (the street canyon's vegetation) is read with its zone, and each
region's [cell zones](#the-cell-zones) from the `topoSetDict` or `setSet` batch its steps read.

`workflow.show` returns the description, read from the file or, when the case has none, as the
import would write it; it also says when a file is there that doesn't load (not a dictionary, a
directory, or over the size limit), or one the open case doesn't hold (written or undone since it was opened).
`workflow.import` writes over neither, nor a symbolic link (to a dictionary, a field or
nothing: the save would write the file it points to); with `replace` it writes over the case's own, whose
comments and hand edits are not kept (`edit.undo` brings them back). In the desktop app, both
commands show in the results card the problems and the import's notes first, then the settings
(version, radiation, components, solver), then the regions with their meshes, steps, patch roles (with what a patch is made of and its type),
materials and cell zones (a box, or the inside of a surface). The case
check reads the file against the case (`workflow.description`): what can't be read in it, regions
and patches the case doesn't have or it leaves out, other kinds, partners that aren't there, a
solid's materials the case doesn't list (or lists with another model), a model the solver
doesn't have for the case's version (one the case's file has too is the case check's to say),
materials of the case it leaves out, and another OpenFOAM version.

The import reads the `createPatchDict` each region's `createPatch` reads (its own when its steps
run it, else `system/createPatchDict` when its mesh does): each patch made of others
(`constructFrom patches`) gets their names as its `from`, and its type as `type` where its role
wouldn't give that one (a patch the region doesn't have is added without a role). One made of a
face set, whose name or sources aren't plain (a pattern with a backslash, a quote, a brace or a
space inside, or one that may not compile), part of which a macro or directive gives, with other keys or a key given twice, or whose `patchInfo` isn't a
dictionary or holds more than a plain type (a mapped or cyclic patch's entries), is noted and
left out (the first 20 of a dictionary,
then a count, for each region reading it); a patch given in two items is made of both items' sources (noted where
it comes again after another patch, whose faces may be the same, through a source both name, a pattern or a patch group: the faces they share may then go
elsewhere, and `workflow.dictionaries` leaves the file as it is). The patches made keep the
dictionary's order among the region's patches (`createPatch` gives a face to the last patch that
takes it); the order of the patches in the description is the order the dictionary makes them in. A region whose mesh
and steps both run `createPatch` is noted: only its own dictionary is read.


### Blocks

A region's `blocks` say what its `blockMeshDict` holds, and `mesh` still says how the mesh is
built: with `mesh blocks;` the blocks are written to `system/<region>/blockMeshDict`, and with
steps in `constant/polyMesh` to the dictionary its `blockMesh` step names
(`system/blockMeshDict.air` above; `system/blockMeshDict` by default). A plain box is the same
with one span along each axis.

```c++
air
{
    kind        fluid;
    mesh        blocks;
    blocks
    {
        x       ( 0 (5 1) 50 (3 1) 60 (3 1) 70 (3 1) 80 (6 1) 230 );
        y       ( 0 (6 1) 100 (5 1) 150 (6 ((0.5 0.5 13.9) (0.5 0.5 0.072))) 250 );
        z       ( 0 (3 1) 10 (5 1) 60 );
        missing ( (1 1 0) (3 1 0) );
        patches { west inlet; east outlet; south side1; north side2; ground ground; top top; missing defaultFaces; }
        faces   { air_to_street ( (2 1 0 ground) ); air_to_windward ( (2 1 0 east) ); }
        noFaces ( street );
        types   { side1 slip; side2 slip; }
    }
    …
}
```

| Key | What |
|---|---|
| `x`, `y`, `z` | the stations along the axis, and between each two `(cells grading)`: the grading is the ratio of the last cell to the first, or blockMesh's sections `((fraction cells-fraction expansion) …)`. Every span has its cells and grading; numbers are written back with the same value (`0.00739296596393882` stays so; `60.00` becomes `60`, and one whose plain text would be longer than 24 characters is written with an exponent, `1e-300`), which OpenFOAM reads as the same number |
| `missing` | the blocks `(i j k)` left out, counted from 0 along x, y and z: the buildings of the street canyon and the 3×3 cases |
| `patches` | each side's patch: `west`/`east` are x min and max, `south`/`north` y min and max, `ground`/`top` z min and max, whatever the case's gravity (the OpenFOAM-8 street canyon, whose height is along y, has its ground at `south`); `missing` the faces around the missing blocks. `defaultFaces` leaves faces to blockMesh's own patch, of type `empty` unless `types` gives it another (the 3×3 cases leave their buildings' faces so, for a `createPatch` to rename) |
| `faces` | single faces of blocks in another patch than their side's, `(i j k side)`: the canyon's floor and walls |
| `noFaces` | patches the dictionary declares without faces, for later steps to fill |
| `types` | patch types given explicitly (`slip`, `symmetryPlane`, …), over what the roles give |

A patch's blockMesh type is the one `types` gives it; else the one its role in the region's
`patches` gives: `wall` for `ground`, `coupled`, `interior` and `bottom` in a fluid or vegetation
region, `patch` for the others, and `patch` for every patch of a solid (as the reference cases
have them; `changeDictionary` makes the coupled ones `mappedWall`); else (no role) `patch`. The
import fills `types` for every patch whose type in the dictionary isn't the one its role (or no
role) gives, so a dictionary is written again with the types it had: the OpenFOAM-8 street
canyon's `slip` sides and top, a `symmetryPlane`, the examples' walls (they carry no mesh, so
their patches have no role).

`mesh.block` sets a region's blocks and writes its `blockMeshDict` from them. Its parameters are
the region, and any part of the grid as JSON (a region without blocks needs `x`, `y` and `z`).
The axes, `missing` and `noFaces` replace the region's; the maps `patches`, `faces` and `types`
merge into them: a key given replaces its entry, `null` takes it away, and the others stay (so
giving one type keeps the others). A new entry goes after the others, in the order of its name
(a JSON object's order isn't kept).

```sh
umcf-cli run --case path/to/case \
  --cmd 'mesh.block={"region":"air","x":[0,[5,1],50,[3,1],60,[3,1],70,[3,1],80,[12,0.5],230],"replace":true}' \
  --cmd 'case.save={}'
```

| Parameter | What |
|---|---|
| `region` | the region of `system/umcfWorkflow` (required) |
| `x`, `y`, `z` | `[0, [5, 1], 50, [10, [[0.5, 0.5, 13.9], [0.5, 0.5, 0.072]]], 230]`: stations, with `[cells, grading]` between |
| `missing` | `[[1, 1, 0], [3, 1, 0]]` |
| `patches` | `{"west": "inlet", …, "missing": "defaultFaces"}` |
| `faces` | `{"air_to_street": [[2, 1, 0, "ground"]]}` |
| `noFaces` | `["street"]` |
| `types` | `{"side1": "symmetryPlane", "top": null}` |
| `dropPatches` | `["air_to_street"]`: patches of the dictionary there, of type `wall` or a constraint type, that the blocks may drop |
| `dropEntries` | `["side1"]`: patches of the dictionary there whose entries besides `type` and `faces` (`neighbourPatch`, `inGroups`, …) may be lost |
| `unreadPatches` | `true` to write over a dictionary whose patches can't all be read (an `#include`, a macro) |
| `dropSettings` | `true` to lose what the dictionary there holds besides its patches (cell zones, curved edges, a scale, other keys) |
| `replace` | `true` to write over a `blockMeshDict` umcfGui didn't write, or one edited since |
| `remove` | `true` takes the blocks out of the description; the dictionary stays, the case's own |

With only `region`, the dictionary is written again from the blocks there. A region without a
`mesh` (as [`case.new`](new-case.md) makes them) gets `mesh blocks;`, its dictionary
`system/<region>/blockMeshDict`, and the outcome says so. A call that changes the grid (its
stations, cells, gradings, missing blocks or single faces) of a region made from a [box](#box)
takes the box out of the description, and says so; `remove` takes the box out with the blocks. A grid with problems
(stations that don't increase, a span without cells or with a section blockMesh would give none, a
missing block outside the grid or listed twice, a `cyclic`, `nonConformal`, `mapped` or `processor`
type, a whole layer of missing blocks, a face without a patch, a single face inside the mesh, more
than 20 000 blocks, more than 10 000 names in `faces`, `noFaces` or `types` (or in `dropPatches`,
`dropEntries`), more than 40 000 missing blocks or 120 000 single faces, a dictionary too large to
read back) is refused and nothing changes. The blocks go into the
description key by key, only those that change, so the comments around them stay (those inside a
key that changes are not kept: the key is written again on one line). The dictionary is written
whole, generated: its header says so (`Written by umcfGui from the case workflow; edit the
workflow, not this file.`) with a checksum of the rest. One without that header, or whose
checksum no longer matches (edited by hand), is written over only with `replace`, and
`case.save` keeps it in the backup (`.umcfgui/backup/`); the outcome says so. `edit.undo` takes
the blocks and the dictionary back together. The vertices are those of the whole grid, x first,
then y, then z; each block is a hex of one cell of it, its vertices in blockMesh's order
(right-handed), and each boundary face is listed pointing out of its block. Faces left to
`defaultFaces` get a `defaultPatch { name defaultFaces; type empty; }` (its type from `types`
when given), which is blockMesh's
default said out loud.

The patches are listed in the dictionary in the grid's order: the sides' (west, east, south,
north, ground, top, missing, as `patches` has them), then those of single faces (in the order of
`faces`), then those without faces (`noFaces`).

What the dictionary it replaces makes is read before it is written over, and nothing of it is
lost unsaid but its comments, layout and banner (that file is in the backup once the case is
saved). Its patches are read whole: those of `boundary`, or of the older `patches ( type name
( faces ) … )` (which blockMesh reads instead when both are there; a note says so), and its
default patch when blockMesh leaves faces to it: the faces of its hexes no other hex shares (by
their vertex labels, as blockMesh's topology matches them) that no patch lists, whether the
dictionary is a grid or not (the 3×3 cases' `buildings`, say). That patch is its
`defaultPatch`, `defaultFaces` of type `empty` unless it names or types it otherwise (without a
type, `empty`, as OpenFOAM-8 takes it; OpenFOAM-12 asks for one; a note says so). Besides its
patches, it is read for what the blocks don't hold: cell zones named by blocks (a solid's
materials are such zones), curved `edges`, projected `faces` and `geometry`,
`mergePatchPairs`, a `convertToMeters` or `scale` other than 1, and any other key at its top
(`fastMerge`, `checkBlockFaceOrientation`, `namedVertices`, a variable of its own), a key given
twice, expressions in its vertices or blocks (`$macros`, `#calc`); blocks that can't all be read
for their cell zones are said so. The outcome lists each patch
whose type changes (`inlet patch → wall`, after a role was given, say; `typesChanged` in its
data), each patch the blocks drop or add (`patchesRemoved`, `patchesAdded`), the entries besides
`type` and `faces` that are lost (`entriesLost`) and the rest it held (`settingsLost`). The call
is refused, and nothing changes, when:

- a `wall` (the fields' wall functions need one) or a constraint type (`symmetryPlane`,
  `symmetry`, `empty`, `wedge`, `cyclic…`, `processor…`, and OpenFOAM-12's `nonConformalCyclic`,
  `nonConformalError` and `nonConformalProcessorCyclic`, which the fields' conditions are of)
  would change, unless this call's `types` gives the patch its new type;
- a patch of such a type would be dropped, unless `dropPatches` names it (a patch renamed in the
  description reads as one dropped and one added, and the refusal says so);
- a patch's other entries (`neighbourPatch`, `inGroups`, `sampleMode`, …), which the blocks
  don't hold, would be lost, unless `dropEntries` names the patch;
- it holds cell zones, curved edges, projections, merged patches, a scale or other keys, unless
  `dropSettings` is `true`;
- the region's `blocks` entry in the description doesn't read whole (a value it can't read, or an
  `#include`, a `$macro` or a value without a key in it or in its `patches`, `faces` or `types`:
  the parts not read would be taken for absent and lost): it is mended by hand first, or taken
  out with `remove`; `workflow.patch` renaming a patch of the region is refused then too;
- another region's mesh reads the same dictionary (it would change that region's mesh too; the
  import notes such a dictionary);
- the dictionary's patches can't all be read (an `#include` or a macro at its top or in a patch,
  a type given by a macro, a list of another shape, a name given twice, a block that isn't a
  hex, one point under two vertex labels, so that the faces left to its default patch can't be
  told), unless `unreadPatches` is `true`.

The default patch is typed like the others: `types { defaultFaces patch; }` writes
`defaultPatch { name defaultFaces; type patch; }` (a snappyHexMesh background's open sides, say),
and the import fills it from the dictionary's `defaultPatch`. A `defaultPatch` named otherwise
(`floor`) is read as a patch of that name, its faces the sides' or single faces like any other's,
and written so: the same faces in the same patch, listed in `boundary`.

A `cyclic…`, `nonConformal…`, `mapped…` or `processor…` type in `types` is a problem of the grid:
it needs entries the blocks don't hold, so it is given after blockMesh (`changeDictionary`, `createPatch`). The grid's size is bounded
before anything is written: 20 000 blocks, 10 000 stations along an axis (9 999 spans; the
description, the parameters and the import take as many), 10 000 names in each of `faces`,
`noFaces` and `types`, 1 000 sections in a
grading, and a dictionary that reads back: 48 MB and 3 000 000 tokens (as the dictionary
parser counts them, whitespace included: about 20 000 plain blocks), and no larger than the
case reads a dictionary (4 MB by default). In the desktop app it is *Block mesh* in the *More*
group of the *Mesh* tab: a [form](desktop.md#forms) of the region (starting on the first with
blocks), a table for each axis (a row per station, with the cells and the grading to the next:
a ratio, or sections `fraction cells-fraction expansion; …`; *+ Station* and *−* add and take
rows away; an axis of more than 200 stations is edited as text, a row a line), the missing
blocks (ticked on a layer of the grid, x across and y up, for grids of up to 40 blocks along x
and y; and listed, a block `i j k` a line), each side's patch (empty: none), *Write over a
blockMeshDict edited by hand* and *Take the blocks out of the description*. It is filled from
the region's blocks (choosing another region fills it from that one's, what was typed going;
*Back to the form* from *Edit as JSON* fills it again from the blocks of the region the JSON
names, as they are then, with the JSON over it; after
another command, the fields not typed in follow the region's grid as it is then); what is
left as it was filled is left out of the parameters (the region
keeps it), so *OK* sends only the axes, missing blocks and sides changed (a side emptied as
`null`). Single faces, patches without faces and types are kept from *Edit as JSON*. While it
is open, the 3D view previews the grid the form makes (its stations strong, its cells' lines
faint where the grading puts them, at most about 120 along an axis, and the missing blocks by
their edges, the first 2000; on the GPU and the CPU alike), on its own when the browser shows
nothing (a case without a mesh or surfaces), and the card says its blocks and cells, and when
*OK* takes the region's box out; what keeps it from being made (a value the command refuses, a
problem of the grid) is said there instead.

`workflow.import` reads a region's blocks from its `blockMeshDict` when that is a grid: its
blocks' vertices on stations along x, y and z, each block one cell of that grid (its vertices
in any of blockMesh's right-handed orders), each span with the same cells and grading in every
block (an `edgeGrading` the same along each direction counts as a `simpleGrading`), a face of a
patch on the boundary of the blocks, `convertToMeters` 1 and no curved edges, `#include`,
`$macro` or key the blocks don't hold, and no point under two vertex labels in its blocks
(blockMesh joins blocks by their labels, so it keeps a baffle there the grid wouldn't). A block
numbered against an axis has its grading turned
round: a ratio inverted, sections in the other order with their expansions inverted. Sections
are turned round only when blockMesh shares the span's cells among them alike from either end
(OpenFOAM's `lineDivide` rounds each section's share and gives what is lacking to the first of
the largest share, so tied sections would get their cells otherwise; umcfGui follows the same
rule, checked against blockMesh's own points by the opt-in test), and only when they are
positive numbers; else the dictionary isn't read as a grid, and the note says why. A grid whose
sections blockMesh would share so that one gets no cells (0.9, 0.05 and 0.05 of 3 cells) is a
problem: more cells, or fewer sections. Each side's patch is
the one most of its faces are in, the others' faces listed in `faces`; the types go into
`types` as above. A region without a mesh gets the patches its blocks name, without a role, in
its `patches`. A dictionary that isn't such a grid is left as it is and named in the import's
notes, with why. The examples' dictionaries and the 3×3 cases' fluid, vegetation and street
regions are grids; the 3×3 cases' `buildings` (blocks spanning several stations) and `roofs`
(separate boxes) are not. Written again from the grid, each makes the same mesh in blockMesh, on
OpenFOAM-12 and -8 (an opt-in test, `UMCF_SOLVER=1`, on the examples, the 3×3 cases' meshes of
up to a million cells and a block numbered against its axes with sections): the same numbers of
points, faces and cells, the same points within a relative 1e-9 of the domain's size (a grading
turned round is computed from the other end, so its points can differ by rounding), and the
same patches with their types and sizes. The written
dictionary isn't the same text: its patches are listed in the grid's order (the sides', then
the single faces', then those without faces), so the faces are numbered otherwise (other
`startFace`s, owners and neighbours), and the comments and banner of the dictionary it replaces
are not kept (that one is in the backup once the case is saved).

The case check (`workflow.blocks`) reads each region's blocks: the grid's problems, a patch the
region's `patches` don't list, a patch on a side its role doesn't fit (an inlet on top, say; a
side's patch counts there only where it still has a face once `faces` took theirs; the ground
and top are the sides across the gravity of `constant/<region>/g`, else `constant/g`; without
either, or with one that isn't three finite numbers not all 0, z is taken as up and the warning
says so), a `blockMeshDict` that isn't there, doesn't load, or isn't what the blocks make
(edited by hand, written from other blocks, or a patch's type the blocks' `types` or its role
give otherwise now). The grid's
problems are listed together, the first 20 of them and then how many more; so are the patches
the description doesn't list, and the patches where a role doesn't fit, 20 of each.

`workflow.patch` renaming a patch renames it in the region's blocks too (sides, single faces,
patches without faces, types), and refuses a new name the blocks already use for another
patch. While the region has blocks it renames no patch to or from `defaultFaces`, the faces left
to blockMesh (that would join or split them): change the blocks with `mesh.block` instead.

### Box

A box around the case's STL surfaces is the simplest block mesh: one block from the surfaces'
bounds plus a margin on each side, as a background for snappyHexMesh or a mesh of its own. A
region's `box` says what its [blocks](#blocks) are made from:

```c++
air
{
    kind        fluid;
    mesh        blocks;
    blocks      { … }                       // made from the box
    box
    {
        surfaces ( buildings.stl trees.stl );   // in constant/triSurface
        margin   ( 100 200 50 50 0 60 );        // west east south north ground top
        cellSize 2;                             // or cells ( 200 75 40 );
    }
}
```

| Key | What |
|---|---|
| `surfaces` | the STL surfaces of `constant/triSurface` whose bounds the box is around: file names ending `.stl`, `.stlb`, `.stl.gz` or `.stlb.gz` |
| `margin` | how far the box reaches past the bounds on each side: `west`/`east` along x, `south`/`north` along y, `ground`/`top` along z, as the blocks name the sides |
| `cellSize` | the cells' size: cubes, the box grown by less than a cell so that each axis is a whole number of cells: at the far end of each axis (east, north, top), except along the gravity, where it grows away from the ground (at `ground` with the gravity along +z, where `top` is the ground); a length within rounding of whole cells keeps its end, so the box never falls short of the bounds plus margins |
| `cells` | instead of `cellSize`, the cells along x, y and z: the box is as the bounds and margins make it |
| `made` | written by `mesh.box`: a checksum of the blocks it made (their stations, cells, gradings, missing blocks and single faces), so that blocks edited since are told from a box or surfaces that changed |

`mesh.box` reads the surfaces (each as OpenFOAM reads it: ASCII or binary, compressed or not),
makes the region's blocks from their bounds and the box, one block with one span along each axis
and a grading of 1, and writes the `blockMeshDict` from them as [`mesh.block`](#blocks) does:
generated, refused over one edited by hand without `replace`, nothing of the dictionary there
lost unsaid. The outcome is `mesh.block`'s, with the box (`box`), the surfaces' bounds
(`bounds`) and whether the box changed (`boxChanged`).

```sh
umcf-cli run --case path/to/case \
  --cmd 'mesh.box={"region":"air","margin":[200,400,200,200,0,150],"cellSize":17.5}' \
  --cmd 'case.save={}'
```

| Parameter | What |
|---|---|
| `region` | the region of `system/umcfWorkflow` (required) |
| `surfaces` | `["buildings.stl", …]`; default: the region's box's, else every STL surface in `constant/triSurface` |
| `margin` | `50` (every side but the ground, which is 0, so the box stands on the surfaces' bottom), or six `[west, east, south, north, ground, top]`, each 0 or more |
| `cellSize`, `cells` | one of the two: `2`, or `[200, 75, 40]` |
| `patches`, `types`, `noFaces` | as `mesh.block` takes them |
| `reshape` | `true` to replace blocks that weren't made from the region's box, or aren't what it made (edited since) |
| `replace`, `dropPatches`, `dropEntries`, `unreadPatches`, `dropSettings` | as `mesh.block` takes them, for the `blockMeshDict` there |
| `remove` | `true` takes the box out of the description; the blocks stay as they are |

Each part defaults to the region's box, so with only `region` the blocks are made again from the
box there (after a surface was moved or replaced, say). A region without a box needs `margin` and
`cellSize` or `cells`. The ground is the side the gravity points to, as the case check takes it
(`constant/<region>/g`, else `constant/g`, else z down): with the gravity along z it is
`ground`, in the OpenFOAM-8 street canyon (y up) `south`; the outcome names it (`ground`), and
says so when no `g` was read and z was taken as up. One `margin` leaves it 0, and a
`cellSize` grows the box away from it. A region without blocks gets the sides' patches `ground`
and `top` across the gravity, `inlet` and `outlet` at the low and high ends of the first other
axis and `side` on the two ends of the last (along z: `inlet` west, `outlet` east, `side` south
and north; with y up: `inlet` west, `outlet` east, `ground` south, `top` north, `side` on
`ground` and `top`), which `patches` changes; in a fluid
region, those of them the description doesn't list yet are added with their roles of the same
names, on whichever side `patches` puts them, so the ground is a `wall` and the others `patch`. A region without a `mesh` gets
`mesh blocks;`. Blocks that weren't made from the region's box (given by `mesh.block`, read by
`workflow.import`, or kept when `remove` took the box out: its checksum went with it), or edited since the box made them (their checksum isn't its `made`: other
stations, cells or gradings, even of one span; an edit of the box entry or of the surfaces
isn't one of the blocks) are replaced only with `reshape`:
their stations, missing blocks and single faces give way to the box's, and the patch around
the missing blocks goes, with the `types` of the patches the box no longer has (as any patch the dictionary drops: a wall only when `dropPatches`
names it); the rest stays (`edit.undo` takes it back). The surfaces are read one after the
other, and the command can be cancelled between them. The call is refused,
nothing changed, for a surface that isn't there, doesn't read or has no point with finite
coordinates, a negative margin, a cell size not above 0, an axis without cells, a box without
length along an axis (flat surfaces with margins of 0 along it), or a box of more than
1 000 000 000 cells (a cell size in millimetres for a case in metres, say); as by `mesh.block`
for the dictionary. The box goes into the description key by key, only those that change.
A later `mesh.block` that changes the grid's stations, cells, gradings, missing blocks or single
faces takes the box out, since the blocks are no longer what it makes; one that changes only
patches or types leaves it. The case check (`workflow.blocks`) names a box without blocks, one with a
problem of its own, and surfaces it names that the case doesn't have; it doesn't read the
surfaces, so a surface changed since is found by `mesh.box` with only `region`. In the desktop
app it is *Box mesh* in the *More* group of the *Mesh* tab: a [form](desktop.md#forms) (the
region, starting on the first with a box; its surfaces; the six margins; the cell size or the
cells along each axis; *Replace blocks not made from the box* and *Write over a blockMeshDict
edited by hand*), filled from the region's box when it has one. While it is open, the 3D view
previews the box the form makes (its sides, its stations strong and its cells' lines faint, at
most 120 along an axis; on the GPU and the CPU alike) and the card says its size, its cells and
which side is the ground, before anything is written. The preview is of the parameters *OK*
sends (what *Edit as JSON* kept too, one margin for all say), with the region's box for what
they leave out, as the command takes them; what keeps it from being made (a margin missing, a
cell size and cells both given, a value the command refuses, a region the description doesn't
have, a surface that doesn't read) is said there instead. The surfaces' bounds are read in the
background (the status bar shows it, *Cancel* stops it), again only after a geometry command,
an undo or redo, or another case.
Patches, types and the other options go through *Edit as JSON*.

### Snappy

A region meshed from the case's STL surfaces by snappyHexMesh, from a background of
[blocks](#blocks) (a [box](#box) around the surfaces, say): its `snappy` entry says which
surfaces it is made with and how, and its `snappyHexMeshDict` is written from it.

```c++
air
{
    kind        fluid;
    mesh        ( blockMesh "system/air/blockMeshDict" snappyHexMesh "system/snappyHexMeshDict.air" );
    blocks      { … }
    snappy
    {
        inside     ( 1 1 5 );               // locationInMesh: a point in the cells the region keeps
        surfaces
        {
            buildings { mode cut; level ( 2 3 ); layers 2; features 3; }   // buildings.stl
            trees     { file trees.stl; mode refine; distance ( ( 1 3 ) ( 3 2 ) ); }
        }
        boxes      { street { min ( 0 0 0 ); max ( 40 30 4 ); level 1; } }
        expansion  1.2;
        firstLayer 0.15;
    }
}
```

| Key | What |
|---|---|
| `inside` | a point in the cells the region keeps (snappyHexMesh's `locationInMesh`): outside every surface that cuts, inside the blocks (not in a missing block). The vegetation region is the air without the trees, so its point is outside them too, as the air's |
| `surfaces` | by name, each surface of `constant/triSurface` the mesh is made with (1000 surfaces and boxes at most) |
| `file` | the surface's file: `<name>.stl` unless another is given (`.stl`, `.stlb`, `.stl.gz`, `.stlb.gz`; no space or quote, which OpenFOAM doesn't take in a file name, nor `;`, braces, parentheses, `$` or `#`, which would change the dictionary it is written into) |
| `mode` | `cut`: the mesh ends at the surface (the buildings cut out of the air, the trees out of the vegetation), which becomes a patch of the surface's name (`<name>_<solid>` for each solid of a surface of several), its type from the patch's role as for the [blocks](#blocks) (`ground`, `coupled`, `interior`, `bottom`: `wall`); `refine`: only the cells near it are refined (the air around the trees) |
| `level` | a cutting surface's refinement levels, the least and the most (at sharp angles), each halving the cells' size, 10 at most |
| `distance` | the cells within each distance of the surface refined to its level, the nearest first (the distances growing, the levels not; 100 at most); a refining surface's, and a cutting one's besides its `level` |
| `layers` | cells added along a cutting surface (100 at most) |
| `features` | the level the surface's feature edges are refined to, read from `constant/triSurface/<stem>.eMesh`, which `surfaceFeatures` writes (`mesh.snappy` lists the surface in `system/surfaceFeaturesDict` and gives the workflow `features yes;`); an uncompressed surface only |
| `solids` | written by `mesh.snappy` for a cutting surface whose file has several solids: their names as OpenFOAM makes them, each a patch `<name>_<solid>` of a cutting surface, with the surface's layers and the type its own role gives (solids of different types each get their own `patchInfo`) |
| `boxes` | by name, boxes whose cells are refined to their `level`: `min` and `max` corners |
| `expansion` | the layers' expansion ratio (default 1.2) |
| `firstLayer` | the first layer's thickness; without it, the thicknesses are relative to the cells (the last layer half a cell, at least a quarter) |

The dictionary written is self-contained: castellated and, with a surface that cuts, snapped,
with layers where a surface has them, the feature edges snapped explicitly when a surface has
them, OpenFOAM's own mesh quality settings (`#includeEtc
"caseDicts/mesh/generation/meshQualityDict.cfg"`), and the rest as OpenFOAM's
`snappyHexMeshDict.cfg` gives it. Like a [`blockMeshDict`](#blocks) written from the blocks it
says it is generated, with a checksum.

`mesh.snappy` sets a region's `snappy` entry, checks its surfaces and writes the dictionary its
`snappyHexMesh` step names. A region meshed by blocks alone (`mesh blocks;`), or without a mesh,
is given the steps `( blockMesh "system/<region>/blockMeshDict" snappyHexMesh
"system/snappyHexMeshDict.<region>" )`, built in `constant/polyMesh` and moved to the region; one
built by steps without `snappyHexMesh` gets it after them. In an OpenFOAM-8 case,
`system/fvSchemes` and `system/fvSolution` are written where the case has none: snappyHexMesh
reads them there, and a case of regions has them only in each region's directory.

`system/surfaceFeaturesDict` is written with it, for all regions at once: it lists each surface
whose feature edges a region's `snappy` entry asks for (`features`), once (and, for a region
whose mesh snappyHexMesh makes from a `snappyHexMeshDict` of the case's own, not one umcfGui wrote
from the entry (one edited by hand, or one an entry holds only in part, as `workflow.import`
leaves it, or one left by `remove`), each surface whose `.eMesh` that dictionary reads, by its `features` and `geometry` alone,
whatever else it holds; while it reads an `.eMesh` of no surface file it names, doesn't load,
or has features that can't be read in full (`features $macro;`, an item that isn't
`{ file …; }` or has an `#include` or `$macro` of its own, an `#include` or `$macro` that may bring them: OpenFOAM's own header,
`#includeEtc "caseDicts/mesh/generation/snappyHexMeshDict.cfg"`, isn't one, its `features` being
empty; `castellatedMeshControls` or `geometry` given twice; more than 1000 features or geometry
entries), the dictionary isn't written, also with `replace`, noted), and `surfaceFeatures`
writes their `.eMesh` files from it (the edges where faces meet at less than 150°, and the open
and non-manifold ones), the same in OpenFOAM-8 and -12. It is generated as the
`snappyHexMeshDict` is, with a checksum, and written again whenever `mesh.snappy` changes what it
lists (also to list no surface, when the last one asking for features is taken out); the workflow
is given `features yes;` when a surface asks for features, so that `Allprepare` runs
`surfaceFeatures` first. One edited by hand or not written by umcfGui is kept while it lists
every surface asking for features (in its `surfaces`, or, without that list, in the dictionaries
of its own each surface may have, as `surfaceFeatures` reads it); when it doesn't, a note names
the surfaces missing, and `replace` writes it from the entries.

```sh
umcf-cli run --case path/to/case \
  --cmd 'mesh.box={"region": "air", "margin": 20, "cellSize": 2}' \
  --cmd 'mesh.snappy={"region": "air", "inside": [1, 1, 5],
    "surfaces": {"buildings": {"mode": "cut", "level": [2, 3], "layers": 2, "role": "coupled"},
                 "trees": {"mode": "refine", "distance": [[1, 3], [3, 2]]}},
    "boxes": {"street": {"min": [0, 0, 0], "max": [40, 30, 4], "level": 1}}}' \
  --cmd 'workflow.scripts={}' --cmd 'case.save={}'
```

| Parameter | What |
|---|---|
| `region` | a fluid or vegetation region of `system/umcfWorkflow` (required) |
| `inside` | `[x, y, z]`; required for a region without a `snappy` entry |
| `surfaces` | `{"buildings": {…}, …}`: each merged into the surface of its name, a key given `null` taken away (`"features": null`), a surface given `null` taken out; a new surface needs its `mode`. Its keys are the entry's (`file`, `mode`, `level`, `distance`, `layers`, `features`) and `role`, the role given to a cutting surface's patch (each of its `<name>_<solid>` patches) in the description. A surface switched to `refine` loses its `level` and `layers` (a refining surface has neither: a call that gives them is refused). Without a `role`, when a cutting surface's file gained or lost solids, a patch it makes that the description doesn't list yet takes the role the patches it made before all had (not when they had a partner: the outcome lists such patches, for `workflow.patch` to give each its role and partner) |
| `boxes` | `{"street": {"min": […], "max": […], "level": 1}}`, merged as the surfaces |
| `expansion`, `firstLayer` | numbers; `null` takes either away |
| `background` | the region whose background mesh it starts from (`"air"`), or `null` for a `blockMesh` of its own ([below](#background)) |
| `replace` | `true` writes over a `snappyHexMeshDict`, and a `surfaceFeaturesDict` that doesn't list every surface asking for features, edited by hand or not written by umcfGui (case.save keeps them in the backup); not the `surfaceFeaturesDict` while a region's own `snappyHexMeshDict` reads features that can't be told |
| `remove` | `true` takes the `snappy` entry out (its dictionary stays, the case's own, and so do the surfaces in `system/surfaceFeaturesDict` whose `.eMesh` it reads; while what it reads can't be told, `system/surfaceFeaturesDict` isn't written, noted) |

Before anything is written, each surface is read as OpenFOAM reads it (the call can be cancelled
between them) and the call is refused, nothing changed, for a surface that isn't there or doesn't
read, a patch name made twice (two cutting surfaces, or a cutting surface and a patch of the
region's blocks, other than one they declare without faces (`noFaces`), which snappyHexMesh
fills), an inside point outside the region's blocks or in one of their missing blocks (on a face
between blocks: in all of them), where snappyHexMesh would find no cell, an inside point inside a
closed surface that cuts (it would keep the building's inside and cut away the rest), a problem of the entry itself (a cutting surface without a level, levels that don't go
down away from a surface, a box without a length along an axis, …), a solid region, a region
split from another, or a dictionary another region's mesh reads too. What the outcome notes
instead: a cutting surface that isn't one closed surface (open edges, or edges of more than two
triangles, as where its solids share faces: whether the inside point is inside it isn't checked,
and the mesh leaks through any holes unless the blocks' sides close them; `geometry.check` lists
them), a
cutting surface reaching past the blocks (cut at their sides) or outside them (it cuts nothing),
a region without blocks (where the inside point and the surfaces are isn't checked), an inside point
on a face between the blocks (snappyHexMesh may not tell which cell holds it), an
OpenFOAM-12 case with `constant/geometry` (its snappyHexMesh reads the surfaces there, not those
checked in `constant/triSurface`), `system/surfaceFeaturesDict` written or `features yes;` given
(or a `surfaceFeaturesDict` of the case's own that doesn't list a surface asking for features),
and cutting surfaces' patches the
description doesn't list (without a role: `patch`). Each cutting surface's solids are recorded in
its entry as the file has them now; `geometry.import`, `geometry.trees`, `geometry.repair` and
`geometry.scale` say when a snappy entry reads the surface they change, for `mesh.snappy` to be
run again. The outcome names the dictionary, whether it
was written, the entry, and each surface's patches, bounds and whether it is closed. The case
check (`workflow.snappy`) names the entry's problems, a mesh that doesn't run snappyHexMesh,
surfaces the case doesn't have, patches the description doesn't list, a patch name made twice
(two cutting surfaces, or a cutting surface and the blocks, other than a `noFaces` patch), features no step makes,
a `snappyHexMeshDict` that isn't what the entry writes (missing, written from another entry,
or edited by hand so that it holds something else: one of the case's own holding what the entry
does, the cutting surfaces' patch types those of their roles, its other settings its own, is
only an Info, which counts the notes the import makes on what the entry can't hold of it, lost
when `replace` writes it), and a `system/surfaceFeaturesDict` missing, written from other entries, or
of the case's own and not listing a surface asking for features; it doesn't read the surfaces. In the desktop app it is *Snappy mesh* in the
*More* group of the *Mesh* tab: a [form](desktop.md#forms) of the region (the first with a
snappy entry to start, else the first fluid), filled from its `snappy` entry when it has one: the
inside point, two tables, the layers' expansion and first thickness (empty: the region's; `null`
in *Edit as JSON* takes either away), *replace* and *remove*. The *Surfaces* table has a row per
surface: its name, file (picked from the case's surfaces; empty: `<name>.stl`), mode (`cut` or
`refine`), level (the least and the most, `2 3`; one number for both), distances and levels of a
refining surface, the nearest first (`1 3; 3 2`), layers and feature level. The *Refinement boxes*
table has a row per box: its name, min and max (`x y z`) and level. Only what changed from the
entry is sent, by name, as the command merges it: a cell changed, a cell emptied as `null` (a box's
cells are all needed), a row added with the cells given, a row taken away as `null`; a cell retyped
to the same value (`2` for `2.0`, an empty file for `<name>.stl`) is unchanged, and after another
command the cells not typed in follow the entry (a row added that the entry gained meanwhile: the
entry's in the cells left empty). If another command takes the entry away while the card is open,
or a region without one is chosen, only the rows typed over or added stay, to be sent as new (a
region with an entry chosen fills the tables from it). A name typed twice is kept for *OK* to
refuse while its first row stays (with the first gone, when it was typed over or added). A row
renamed is the surface or box taken out and a new one added (a surface's role and solids go with
the old name). The form refuses a row without a name, a name twice, a surface without its mode, a
box with a cell empty, and a cell that doesn't read; an entry the table can't show (a name or file
with a `|`, a name, file or mode starting or ending with a space, a number that isn't finite, …) is
counted on the card and left as it is (a row typed there is added, or, by a name the entry has,
merges into that surface or replaces that box). An empty file is `<name>.stl`; an empty inside
point isn't sent (the entry's stays). A cutting surface's patch role goes through *Describe a
patch* or *Edit as JSON* (`role`): what the JSON gives that a table can't hold (also a row the
table hasn't, without a surface's mode or a box's min, max and level) is sent as the JSON has it,
the table not offered (changed in *Edit as JSON*); the card's line says so, and of the inside point
too.
While the card is open, the 3D view shows the region's blocks (as the *Block mesh* card previews
them), the refinement boxes by their edges and the inside point as a small cross, in a colour of
their own (on the GPU and the CPU alike), as they are typed, framed by them when nothing else is
shown; the card counts the surfaces and boxes and says a box that doesn't read, an inside point
that doesn't read, one outside the blocks or on their sides, or inside a missing block, and a
region without blocks; tables of more than the command's 1000 rows (surfaces and boxes together)
are counted, not read or drawn. The command checks the rest when *OK* runs it.
Checked with snappyHexMesh on OpenFOAM-8 and -12: a building cut out with two layers, the cells
around a tree and in a box refined, `checkMesh` without a failed check; with the building's
feature edges, `surfaceFeatures` from the written dictionary first (and with an empty list).

`workflow.import` reads a region's `snappy` entry from the `snappyHexMeshDict` its
`snappyHexMesh` step reads, where the case has one: each STL surface of its `geometry` (with the
solids of the patches `<surface>_<solid>` it made in the region's mesh, where it made several,
at most 1000, and the mesh isn't still the blocks' alone: a patch of the blocks declared
without faces is snappyHexMesh's to fill; OpenFOAM-12's
form, `name { type triSurfaceMesh; file "x.stl"; }`, or OpenFOAM-8's, the key naming the file and
`name` the surface) that cuts (`refinementSurfaces`, its `level`) or refines by distance
(`refinementRegions`, `mode distance`), or both; each box refining the cells inside it
(`mode inside`, its `level`, OpenFOAM-12's, or `levels` of one pair; OpenFOAM-8 reads
`levels` only); the feature levels of the
surfaces' `.eMesh` files (`levels` before `level`, as OpenFOAM reads them; a refinement by
distance from the edges, `levels ((1.5 5))`: the nearest's level, noted); the layers of the cutting
surfaces' patches (a `<surface>_<solid>` patch going to the surface of the longest name it
starts with, noted: the entry gives them to every patch of the surface; when `addLayers` is on; patches of one surface with different numbers: the most,
noted); the inside point, as the case's version takes it (OpenFOAM-12: `insidePoints` of one
point, else `insidePoint`, else `locationInMesh`; OpenFOAM-8: `locationInMesh` only), the
expansion ratio and, with absolute sizes, the first layer's thickness. What the entry can't hold is noted and left out: other
geometry (a sphere, a cylinder), a scaled surface (`scale`: `geometry.scale` scales the file)
and a surface's other keys (`minQuality`), a box that isn't a refinement inside, a surface that
neither cuts nor refines, a surface making a `faceZone` or `cellZone` (it doesn't cut the mesh:
its refinement by distance alone is kept), layer sizes other than those the entry writes
(`finalLayerThickness 0.5` and `minThickness 0.25`, or a tenth of the first layer), an expansion
ratio below 1, a cutting surface's patch type other than its role's (`patchInfo`, the
surface's or its solid's, against each patch it makes, `<surface>_<solid>` for each solid: the
entry writes the role's), `patchInfo` beyond its type (`inGroups`), `singleRegionName false` (the entry's
patches are named as with it on; switches are read as OpenFOAM reads them, `y`, `n`, `0` and `1`
too), an `expansionRatio` that isn't a number (a `$macro`), a name given to more than one surface
or box (each is left out), a surface or box the entry would refuse (a file that isn't STL, such as
`.obj`, a level above 10, a name OpenFOAM doesn't take: the others are kept), levels or types
per solid (`regions`), surfaces, regions and layers named by a pattern (`"walls.*"`), a
patch's layer settings of its own (`expansionRatio` in its `layers` entry), outside points, an `#include` or
`$macro` in `geometry`, `castellatedMeshControls` or `addLayersControls` (not followed: what it
brings isn't read; at the top, noted when it may give `addLayers`), a macro where a number goes,
and snappyHexMesh's other settings (snapping, quality: `mesh.snappy` writes its own). Several
inside points (`insidePoints`, `locationsInMesh`) give no entry; when none is given, or nothing
is left, the notes say why each part was left out. A `snappyHexMeshDict` the meshes of two
regions read is noted (`mesh.snappy` writes it for neither until each has its own). The dictionary
is left as it is; `mesh.snappy` with `replace` writes it from the entry. On the 3×3 cases the air's
refinement around the trees and the vegetation's cut, levels, features and first layer are read
this way.

#### Background

A region can be meshed from the background mesh of another, as the `windAroundBuildings`
tutorials mesh the vegetation: one `blockMesh` for the air, kept, then `snappyHexMesh` for the
air and again for the vegetation from the same background. Its mesh then starts with
`background <region>` instead of `blockMesh`:

```c++
vegetation
{
    kind        vegetation;
    mesh        ( background air snappyHexMesh "system/snappyHexMeshDict.vegetation" );
}
```

`Allprepare` keeps a copy of what the air's `blockMesh` made (and nothing after it: the air's own
`createPatch` and `snappyHexMesh` change only its mesh) in `constant/polyMesh.background.air`,
marked as its own with a `.umcfgui-kept` file inside before the copy (so one stopped part way
is still its own, replaced by the next run and removed by `Allclean`), puts it into `constant/polyMesh` (without
the mark) before each region meshed from it runs its other steps, and removes it after the last.
A `constant/polyMesh.background.air` there without the mark isn't `Allprepare`'s: it stops
before touching it, and says so. `Allclean` removes a marked one, should `Allprepare` have
stopped before, and leaves one without the mark.
The region it starts from is one listed before it, built by steps of its own that start with
`blockMesh` (not from a background itself, not `mesh blocks;`, not split); else
`workflow.scripts` refuses to write the scripts, and the case check (`workflow.blocks`) names it,
and blocks the region has of its own, which its mesh doesn't read.

`mesh.snappy` takes `background`: the region whose background it starts from (refused unless the
scripts could keep it), or `null` for a `blockMesh` of its own again
(`system/<region>/blockMeshDict`); without it the mesh stays as it is. The inside point and the
surfaces are then checked against that region's blocks, and a patch of its blocks counts as a
clash as the region's own would; the outcome notes blocks of the region's own (which its mesh
doesn't read) and the background's block patches the region doesn't list (they come into its
mesh: `workflow.patch` gives them their roles; the case check names them too). An empty name is
`null`. While another region starts from its background, a region's mesh keeps its own
`blockMesh` first: `mesh.split` refuses to split it, and `workflow.region` with `remove` lists the
regions that started from it (`vegetation/mesh (background)`). `mesh.block` and `mesh.box` refuse
a region meshed from a background: its blocks are the other region's. `background: null` leaves
a region that already starts with its own `blockMesh` as it is (its dictionary too), and gives
one switched back from a background the `blockMesh` from `system/<region>/blockMeshDict`,
whichever dictionary its `blockMesh` read before the background replaced it (the outcome notes
one of another name when the background is set); a region without a snappy entry gives `inside` with it, and a solid's mesh steps are
written in `system/umcfWorkflow` by hand. On the card it is *Background from*, filled from the
region's mesh and offering the regions listed before it that it can start from (empty: its own
`blockMesh`, sent as `null` when emptied); the 3D view then shows that region's blocks, and the
card checks the inside point against them.

```sh
umcf-cli run --case path/to/case \
  --cmd 'mesh.snappy={"region": "vegetation", "background": "air", "inside": [1, 1, 5],
    "surfaces": {"trees": {"mode": "cut", "level": [3, 3]}}}' \
  --cmd 'workflow.scripts={}' --cmd 'case.save={}'
```

### Split

A region whose mesh is another region's split by a cell zone: the copy's cells outside the zone.
The street canyon's vegetation is made this way, the air without the trees. Its `mesh` entry
names the region copied, the zone and, when it isn't the copied region's own
(`system/<of>/topoSetDict`), the `topoSetDict` that makes the zone:

```c++
vegetation
{
    kind        vegetation;
    mesh        { from split; of air; zone trees; }
    steps       ( createPatch changeDictionary );
}
```

`workflow.scripts` writes it into `Allprepare` after the region copied (listed before it), then
the region's own steps (OpenFOAM-12):

```sh
rm -rf constant/vegetation/polyMesh
mkdir -p constant/vegetation
cp -r constant/air/polyMesh constant/vegetation/polyMesh
rm -rf constant/vegetation/polyMesh/cellZones constant/vegetation/polyMesh/cellZones.gz constant/vegetation/polyMesh/sets
rm -rf constant/region1/polyMesh constant/region2/polyMesh
runApplication -o -s vegetation topoSet -region vegetation -dict system/air/topoSetDict
runApplication -o -s vegetation splitMeshRegions -region vegetation -cellZones -overwrite -noFields
if [ ! -d constant/region1/polyMesh ] || [ -d constant/region2/polyMesh ]
then
    echo 'region vegetation: the split of air by the cell zone trees left no single part outside it: …' >&2
    exit 1
fi
rm -rf constant/vegetation/polyMesh
mv constant/region1/polyMesh constant/vegetation/polyMesh
rm -rf constant/trees/polyMesh
rmdir constant/region1 constant/trees || true
rm -f constant/vegetation/cellToRegion constant/vegetation/cellToRegion.gz 0/vegetation/cellToRegion 0/vegetation/cellToRegion.gz
```

- The copy loses the cell zones and sets it had (made by the air's own `topoSet`, say):
  `-cellZones` splits by every zone of the mesh, and the tutorial copies the air before its
  zones are made.
- `-overwrite` writes the parts into `constant/` in both versions, not into a time directory that
  depends on the time step; `-noFields` writes none of the region's fields into them (without
  it, the split reads every field of `0/<r>` on the copy).
- `splitMeshRegions -cellZones` names a part after the zone it matches and the cells outside
  every zone `region1` when they are one connected part. That part is the region's mesh, and its
  patch facing the zone is `region1_to_<zone>` (the street canyon's `createPatchDict` makes
  `air_to_vegetation` from it). A zone with no cells, or one that cuts the rest in pieces
  (`region1`, `region2`, …), stops the script with a message, the copy in place of the region's
  mesh. The meshes of parts an earlier split left that it looks at (`constant/region1/polyMesh`,
  `constant/region2/polyMesh`) are removed before the split, so that the check sees only this one's; no region of the case may be named
  `region` and a number.
- Nothing is removed or written through a symbolic link: before its first line touches
  anything, the script stops when a directory the split writes to or removes from
  (`constant/<r>`, `constant/region1`, `constant/region2`, `constant/<zone>`, `0/<r>`, and in
  OpenFOAM-8 `system/<r>` and its `region1`, `region2` and `<zone>`) is one, and
  `workflow.scripts` writes none while the case has such a link (or `constant/`, `system/` or
  `0/` is one).
- Only what the split made is removed: the zone's mesh, the parts' directories when they are
  empty (a directory with anything else in it stays), the `cellToRegion` maps, and in
  OpenFOAM-8 the `fvSchemes` and `fvSolution` it writes for each part in `system/<r>/<part>/`.
  OpenFOAM-8 also reads a `-dict` given with `-region` below the region's own directory, so the
  path goes up one there (`system/../air/topoSetDict`).

Run on the street canyon (OpenFOAM-8 and -12, by hand: the tests don't run OpenFOAM), the
scripts written from the imported description make the same vegetation mesh as the tutorial's
own (its `boundary`, `points`, `faces`, `owner` and `neighbour`). No script is written when the
zone isn't known, when the zone or `region1` is the name of a region of the case (described or
not: the clean-up works in their directories), when a region is named `region` and a number,
when the dictionary makes other cell zones too (`splitMeshRegions -cellZones` would split those
off as well, writing their meshes to `constant/<zone>`), makes zones that can't be told (it
doesn't read, or its actions use `#include` or a macro), doesn't make the zone, or isn't there
(the script would replace the region's mesh by the copy before `topoSet` stopped it), when the
case has a directory of the zone's name in `constant/` or `system/<region>/` that isn't a
region's (the split writes its part there, and the clean-up takes its mesh), or a time
directory with a mesh of the region (`topoSet` and `splitMeshRegions` read the mesh of the time
they start at, which may be that one and not the copy: the street canyon starts from its latest
time; with results there, the split's `cellToRegion` field is also written into that time's
region directory and stays), or when the region copied isn't built before it.
The fields the tutorial copies into the region after the split (`cp 0/vegetation.bckp/*
0/vegetation/`) are listed by the import and not yet written ([gaps](../gaps.md), row 8).

`workflow.import` reads the split from the scripts: the copy of the mesh into the region (with
the `mkdir` before it), the zones taken out of the copy and the parts an earlier split left, a `topoSet -region <r>` on it (its
`-dict`, OpenFOAM-8's `system/../air/topoSetDict` read as `system/air/topoSetDict`; without one,
the region's own; another option doesn't fit), `splitMeshRegions -region <r> -cellZones` (with or
without `-overwrite` and `-noFields`; another option doesn't fit), the part outside the zone put
in from where the split wrote it (`cp -r 3600/region1/polyMesh constant/vegetation/` without
`-overwrite`, the `mv` from `constant/` above with it; a copy from elsewhere doesn't take it),
and what the split
leaves removed: the parts (`region1`, the zone, `region*`) in `constant/` and `0/` or their
meshes, their `fvSchemes` and `fvSolution` in `system/<r>/`, the maps, and the time directory
when the split wrote one. Anything else is listed, as are a copy no split follows, a `mkdir`
no copy follows, and a split whose part outside the zone is never put in the region (it builds
no mesh there). The zone is the one the clean-up names (`system/vegetation/trees`,
`constant/trees/polyMesh`; not a dictionary's or a region's name) when the dictionary makes it,
else the one cell zone the dictionary makes (its `cellZoneSet` actions, in order: `new` and
`clear` make a zone, `remove` takes it away, and another action on a zone not made yet, which
would stop `topoSet` on the copy, leaves the zones untold).

`mesh.split` sets it: `region`, `of` (the region copied), `zone` and `dict` (default:
`system/<of>/topoSetDict`), in place of the mesh the region had, or `remove: true` to take it
out. It is refused, nothing changed, while the region has blocks or a box (take them out first),
for a zone named as the parts outside it (`region1`, `region2`, …) or as a region (the region
itself too), while a region is named
`region` and a number, a zone of the name of a
directory the case has (`constant/<zone>`, `0/<zone>`, `system/<region>/<zone>`: the split
writes its parts there), a region split from itself, a region whose
[background](#background) another region starts from (a split mesh has none to keep), and names
that aren't plain OpenFOAM words. It says when the dictionary doesn't make the zone, makes others too, or isn't there, and
returns the zones it makes (`zones`).

```sh
umcf-cli run --case path/to/case \
  --cmd 'mesh.split={"region":"vegetation","of":"air","zone":"trees"}' --cmd 'case.save={}'
```

The case check (`workflow.split`) names a split from a region that isn't described, that comes
after it or whose mesh isn't built, a zone that isn't named or that the dictionary doesn't make,
a dictionary that makes other zones too (or one the case doesn't have), and a zone or `region1` named as a region. In the
desktop app it is *Split mesh* in the *More* group of the *Mesh* tab: a
[form](desktop.md#forms) with the region, the region it is split from (only those listed before it
whose meshes the description builds offered), the cell zone (those the dictionary makes offered), the dictionary (left empty for
the copied region's own, so it follows *Split from*) and *Take the split out*, starting on the first split region (else the first vegetation region) and filled from
the region's split when it has one.

### Settings

The `settings` block holds what a case chooses of its settings; every other one is the [one
configuration](new-case.md#the-configuration)'s, or what the case's files say:

| Key | Where the case has it |
|---|---|
| `deltaT`, `endTime`, `writeInterval` | `system/controlDict` (numbers above 0; `endTime` may be 0; `writeInterval` counts in the unit of the case's `writeControl`: time steps, or seconds with `adjustableRunTime`) |
| `turbulence` | each `simulationType RAS` fluid's `constant/<r>/momentumTransport`: the RAS model (`RAS/model`, or `RASModel` where the file has that), one of OpenFOAM's for the case's version (`kEpsilon`, `realizableKE`, `kOmegaSST`, …) or the solver's (`porousrealizableKE`); the one the case's fluids have is accepted too (a model of the case's own library), and a case whose version isn't known takes any name |
| `temperatureLimit` | `( min max )` in kelvin: the bounds of each fluid's `limitTemperature` entries (in the file the solver reads it from: OpenFOAM-12 `system/<r>/fvConstraints`, else `system/<r>/fvOptions`, else `constant/<r>/fvOptions`; OpenFOAM-8 `constant/<r>/fvOptions`, else `system/<r>/fvOptions`; in the entry's `limitTemperatureCoeffs` when it has one, where OpenFOAM reads them) |
| `blending` | `{ dampingThickness 60; alphaCoeffU 0.3; alphaCoeffT 0.3; }`: `blendingCoeffs` in `system/controlDict` |
| `numerics` | the solver numerics per region kind: `{ fluid { SIMPLE { nNonOrthogonalCorrectors 1; } relaxationFactors { equations { "(h\|e)" 0.3; } } } solid { … } vegetation { … } }`, entries of the regions' `system/<r>/fvSolution` under `solvers`, `SIMPLE`, `PIMPLE`, `PISO` and `relaxationFactors` (three levels at most; numbers or plain words such as a solver's name; field names or patterns as keys, brackets balanced; an entry given twice refused), written into every region of that kind and into new ones (a new region: the description's entries over those of the case's regions). An entry goes only where it is one: never over a dictionary of the file nor through a value of it, never a field's dictionary the file's `solvers` hasn't (OpenFOAM would take it before the pattern that covers the field, with only the entries given: one is added by hand), nor a dictionary the file hasn't next to a directive or macro in the dictionary it would go into (an `#include` or `$common` may bring it); a value right under `solvers` is refused (a field's entry there is a dictionary); what isn't written is noted. A pattern key is written quoted. The description keeps the entries chosen, written or not (a note says which weren't), and refuses a value where it holds a dictionary or the other way round. A solver's dictionary needs what its solver reads (a `smoothSolver` its `smoother`): a solver changed in a field's dictionary keeps the dictionary's other entries. Read from a case as what its regions have that differs from the [configuration](new-case.md#the-configuration), per kind what all its regions share (regions of a kind that differ noted), so that choosing them back changes none; a file with a directive or macro at its top noted. Taken `from` a case of another OpenFOAM version, they are left out with a note (give those wanted with `numerics`: a turbulence model taken from it may need its fluids' relaxation, [below](#settings-tested)); those given with `from` go over its entry by entry. `workflow.show` and `workflow.settings` return the values as written, as strings |
| `materials` | the material library: `{ HamstadConcrete { rho 1950; cap 850; lambda1 1.3; lambda2 0; } … }`, each `buildingMaterialModel` the solver has for the version with the coefficients its new materials start from (numbers, or a dictionary of them such as `VanGenuchtenCoeffs`), at least those the solver reads of every material (`rho`, `cap`, `lambda1`, `lambda2`). Not written into the case's materials: they keep theirs, which may differ for one model (layers). `workflow.settings` says so, and whether the library is kept: that needs a `system/umcfWorkflow` that loads and isn't a symbolic link. A model the case's solids have already is taken even when the solver's catalog lacks it (one of the case's own library) |

`workflow.settings` chooses some of them, and `from` takes another case's, read only (a
relative path is from the open case's directory; refused when that case's materials lack a
coefficient the solver reads of every material; those given too come first: `{"from": "../other-case", "endTime": 86400}`): each goes into the case's files where the case has
it, nothing else in them changing, and into the description's `settings` block entry by entry
when the case has one. A temperature limit or blending coefficients in a case without that
component are kept in the description only, with a note, until the component is switched on
([below](#components)). `case.new` takes the same as `settings`, with the same note. A key the block gives twice
is refused until the file is mended. The block holds what was chosen through these commands:
`control.set` and `dict.set` change the case's files only, so after them the block may say
something else than the files (`workflow.import` with `replace` reads them again). `workflow.import` reads them from the case's
files (the library from the solids' materials, each model's first; a model whose materials
differ is noted once, and a material with a macro or a directive among its coefficients is left
out with a note): a value given by a macro or a directive, or differently in two fluids, is left out with a
note. Tested read-only on 23 cases of both versions (the 3×3 cases, the Hong Kong project's
steps, the terrain cases, the examples): each case's settings read, and written back change
nothing. With the solver: a new case with `turbulence realizableKE` and a temperature limit of 283.15
to 370.15 K runs on OpenFOAM-8 with the examples' meshes, and a 3×3 case switched from
`realizableKE` to `kEpsilon` runs.

<a id="settings-tested"></a>The Hong Kong benchmark's settings (`from` its OpenFOAM-8 run
`3_umcFoam_vegLAD1`: `deltaT` 1800, `realizableKE`, the limit 283.15 to 370.15 K, its material
library, its blending coefficients kept in the description) run five steps on the street canyon
example of either version, the temperature limit switched on (`endTime` given as 9000 with
`from`). On OpenFOAM-8 its numerics come along; on OpenFOAM-12 they are left out, and
`realizableKE` with the example's relaxation (0.5 on `U`, `(h|e)`, `k`, `epsilon`) diverges in
the first step on that coarse mesh, the temperature running to the limit's bounds until
OpenFOAM's temperature from enthalpy doesn't converge. With the Hong Kong run's relaxation given
too (`"numerics": {"fluid": {"relaxationFactors": {"equations": {"U": 0.3, "(h|e)": 0.3, "k":
0.3, "epsilon": 0.3, "w": 0.5}}}}`) it runs. Each of its other settings runs alone with the
example's.

```sh
umcf-cli run --case path/to/case \
  --cmd 'workflow.settings={"endTime": 86400, "turbulence": "realizableKE", "temperatureLimit": [283.15, 370.15]}' \
  --cmd 'case.save={}'
```

In the desktop app it is *Choose settings* in the *More* group of the *Case* tab, a
[form](desktop.md#forms) that starts with the case's settings as its files have them: the time
step, end time and write interval, the turbulence model (picked from the RAS models of the
case's version), the temperature limit's min and max, the blending coefficients, and a case to
take settings *From* (*Browse…*). Only what is changed is sent; the material library and the
numerics are edited in *Edit as JSON*, and sent only when changed there. After another command
or an undo, what wasn't changed follows the case, entry by entry (a numerics entry edited
stays, the others follow), in the JSON shown too.

### Components

`workflow.component` switches a [component](new-case.md#components) on or off in a case, in
its files as `case.new` writes them and in the description's `components` when the case has
one (its other components as they are):

| Component | On | Off |
|---|---|---|
| `grass` | `constant/air/grassProperties` (where `case.new` puts it): its model (the one its coefficients are for, else `simpleGrass`) and the `patches` given, which must be `air`'s; the configuration's file when there is none, without the tutorial's patches, and what a file lacks of it filled in; a `grass off;` switched back on (a note when it names no patch). Needs a fluid region named `air` and the radiation | `grassModel none;` (the solver's `noGrass`) in every fluid's `grassProperties`, its coefficients and patches kept for switching it back on |
| `temperatureLimit` | a `limitTemperature` entry in each fluid without one in the file the solver reads its limit from: OpenFOAM-12 `system/<r>/fvConstraints`, else `system/<r>/fvOptions`, else `constant/<r>/fvOptions` (it never reads `constant/<r>/fvConstraints`); OpenFOAM-8 `constant/<r>/fvOptions`, else `system/<r>/fvOptions`; else a new one in `system/`. Its bounds the description's settings', else 273.15 to 373.15 K | every fluid's entries taken out of the file the solver reads them from; their bounds kept in the description's settings when it has none, and those not kept noted; one in a file the solver doesn't read is left as it is, with a note |
| `blending` | `blending true;` in `controlDict`, with `blendingCoeffs` (the description's, else the configuration's) when it has none. Needs the gravity along z and the patches `west`, `east`, `north` and `south` in each fluid's mesh, which the solver's blending layer finds by name (a note when a fluid has no mesh yet) | `blending false;`, the coefficients kept |

A case whose version isn't known, a patch `air` doesn't have, a description that gives
`components` twice, or a link where a file would go is refused, with nothing changed. A component already as asked changes nothing, with a note.

```sh
umcf-cli run --case path/to/case \
  --cmd 'workflow.component={"component": "grass", "on": true, "patches": ["air_to_street"]}' \
  --cmd 'case.save={}'
```

In the desktop app it is *Switch a component* in the *More* group of the *Case* tab: a
[form](desktop.md#forms) of the component, *On* (ticked to start with) and, for the grass, the
patches of air to tick (its mesh's and those the description gives it), those the case's
`grassProperties` names ticked to start with; the patches are sent only when changed (all
unticked: `[]`, an empty `grassPatches` list written, the grass staying on), and only with the
grass switched on; after another command or an undo, the ticks follow the file while none was
changed, a changed selection staying as it is. Its card starts
with the temperature limit.

### Editing the description

Four commands change the description entry by entry, so its comments, order and layout stay
(they change the description only; [`region.add`](new-case.md#adding-a-region) adds a region
to the case itself, and describes it):
a patch kept on one line (`west { role inlet; }`) is written on its line again, with what else
it holds as it was written (a value the reader can't read, a quoted name, another key), and one
laid out by hand over several lines, or holding a macro or a directive, is edited key by key,
its comments kept.

| Command | What |
|---|---|
| `workflow.region` | `region` with `kind` (`fluid`, `solid` or `vegetation`) adds the region or gives it that kind (an empty `materials { }` goes when a solid becomes another kind); with `remove: true` it is taken out, and what still names it (coupled patches, regions meshed from its [background](#background), the radiation) is listed. A solid with materials stays one |
| `workflow.patch` | `region`, `patch` and any of `role`, `partner` (`{"region": "street", "patch": "top"}`), `from` (`["defaultFaces"]`: names, and patterns, a name that isn't a plain word quoted for it, `"\"region.1\""` given quoted; none with a quote, backslash, brace or space inside, nor a pattern that may not compile; at most 64), `type` (not a mapped one; only with `from`, which isn't taken away while it is there), `viewFactors` (`{"nFacesInCoarsestLevel": 1000, "featureAngle": 10}`, the radiation region's patches only) and `name`. `null` takes a role, partner, `from`, `type` or `viewFactors` away; a patch the region doesn't list is added. A new name is followed by the region's [blocks](#blocks) and the partners that named the patch (its own too, when it is coupled to itself, unless the same call sets or takes away its partner) |
| `workflow.material` | `region` (a solid), `material` (the name of its cell zone) and `model` (its `buildingMaterialModel`, or `null`), or `remove: true` |
| `workflow.zone` | `region`, `zone` and its cells: `min` and `max` (a box), or `surface` and `outside` (a closed surface and the points outside it; one point may be given as `[x, y, z]`), a zone described already keeping what isn't given of the same kind; or `remove: true`. The zone's entry is written whole, on one line: a comment inside it isn't kept (those around it are), and a zone whose entry holds another key than `min`, `max`, `surface` and `outside`, a key given twice, a macro or directive (in a value too), or a value without a key, is refused, naming it; a new one goes last ([the cell zones](#the-cell-zones)) |

```sh
umcf-cli run --case path/to/case \
  --cmd 'workflow.patch={"region":"air","patch":"west","role":"inlet"}' \
  --cmd 'workflow.material={"region":"street","material":"brick","model":"Hamstad5Brick"}' \
  --cmd 'case.save={}'
```

They change the description only. The case's own files (the mesh, the fields, the dictionaries
that name patches and materials) follow once they are written from it ([gaps](../gaps.md) rows
4–8); until then, `patch.set` renames a patch in the case. A name is one plain OpenFOAM word
(letters, digits, `_ . - :`, not starting with a digit or `-`). A key the file gives twice (the
reader takes the first, an edit would change the last), and a patch or material with an entry
that ends without its `;` (a key set after it would be read as part of it), are refused until
the file is mended by hand,
and a case without a description gets one from `workflow.import` first. An edit's outcome lists
the problems the file still has. Each edit is one step in the history (Ctrl+Z) and the journal.

In the desktop app they are *Describe a region*, *Describe a patch*, *Describe a material* and
*Describe a cell zone* in the *More* group of the *Case* tab, each a [form](desktop.md#forms)
whose names can be typed or picked from those the description has (*▾*): its regions, the
chosen region's patches, materials and cell zones, the partner region's patches, the solver's material models for the case's version
(the patch card starts on the description's first region, the material card on its first
solid, the zone card on its first region with zones).
Choosing what it describes fills in what the description says of it (a region's kind, a patch's
role, partner, *Made of* (its `from`, apart by spaces) and type, a material's model, a zone's
box or surface and outside point (a surface with more than one outside point shows none: *Edit
as JSON*); a name the description doesn't have keeps what was
typed for it, and clears what another's filled in), and only what is changed from that is sent: a role, partner, *Made of*, type or model emptied is taken
away (`null`). A region's kind is sent as chosen, and a zone's cells as the card holds them (the
box and the surface both, when one was typed over the other: `workflow.zone` takes the one that is
the zone as described for the old). After another command or an undo, what wasn't
typed follows the description. A patch is added with a role, a partner or *Made of* (a type only with *Made of*; a patch without any
goes through *Edit as JSON*: `"role": null`, sent as given). *Back to the form* fills the form
again from what the JSON names, as the description has it then, with the JSON over it; a value
a field can't hold (a name that isn't text) is kept and sent as it is, for the command to
refuse. *Write workflow description*
and *Write the scripts* are forms of their *replace* checkbox; *Write the dictionaries* has the
region (left to choose: every region whose steps run `changeDictionary`, `topoSet` or `setSet`,
whose mesh or steps run `createPatch`, or that is split or split from) and *replace*.
