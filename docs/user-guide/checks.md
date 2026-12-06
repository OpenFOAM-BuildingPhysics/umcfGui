# Checking a case

The case check finds many of the mistakes that make urbanMicroclimateFoam stop at the start,
or compute something other than what the case says (the codes below). Others, such as a
misspelt standard OpenFOAM boundary condition type, are not caught yet.

The check reads nothing beyond what opening the case already read, so it is fast enough to run
again after every edit.

Run it with `umcf-cli check <case>` ([Command line](command-line.md)), or from Rust with
`umcf_validate::check(&case)`. The GUI will run it before a run.

Each problem has a level, a code and the file it is about, and where there is one, the region,
patch and field:

| Level | Meaning |
|---|---|
| **Error** | The run fails, or doesn't do what the case says |
| **Warning** | Probably a mistake, or something the check couldn't verify |
| **Info** | Worth knowing |

## Boundary conditions against the mesh

Every field needs an entry for every patch of its region's mesh. umcfGui picks the entry for a
patch the way OpenFOAM does (in both OpenFOAM-8 and 12):

A key written twice (quoted or not) is merged into its first place, entry by entry: a value
written only the first time is kept, one written again takes the later value.

1. the entry named after the patch;
2. else an entry named after one of the patch's groups. If several match, the one written
   last wins. A patch's groups are its `inGroups` in the `boundary` file, plus the ones
   OpenFOAM adds itself:
   - constraint patches (`empty`, `cyclic`, `symmetryPlane`, …) are in the group of their
     type;
   - wall patches (`wall`, `mappedWall`, `mappedWallVariableThickness`, …) are in `wall`;
   - mapped patches are in `mapped` (OpenFOAM-12) or `mappedPatch` (OpenFOAM-8).

   A group with the same name as a patch is ignored, as OpenFOAM does.
3. else nothing, for an `empty` patch: OpenFOAM gives it `empty` itself;
4. else a quoted key that is exactly the patch name, else the last quoted pattern that matches
   the whole patch name, such as `"(wall|roof).*"`. OpenFOAM reads patterns as POSIX extended regular expressions (glibc's,
   on Linux).

| Code | Level | What it means |
|---|---|---|
| `bc.missing` | Error | A patch has no entry: OpenFOAM stops with *Cannot find patchField entry*. It is only Info when the `boundaryField` takes entries from an `#include` or `$macro`, or has a pattern this check can't read: the entry may be there |
| `bc.no-boundary-field` | Error | The field file has no `boundaryField`, and nothing (`#include`, `$macro`) that could bring one in |
| `bc.constraint` | Error | An `empty`, `wedge`, `symmetryPlane`, `cyclic`, … patch has a condition of another type and no `patchType` naming the patch type. Constraint patches need their own type. Only Info when the entry came from a group or pattern and the `boundaryField` also includes entries (`#includeEtc "caseDicts/setConstraintTypes"` brings group entries that win over patterns) |
| `bc.unused` | Warning | An entry or pattern matches no patch of the mesh: a renamed or removed patch, or a typo. Entries for processor patches (`processor`, `"procBoundary.*" { type processor; }`) are left alone: they are kept for the decomposed mesh |
| `bc.pattern` | Warning | A quoted pattern can't be read the way OpenFOAM reads it: it uses `\d` (a literal `d` for OpenFOAM; `\w`, `\s` and `\b` are fine), has unbalanced parentheses, or is too long. The patches it covers aren't checked |
| `fields.pending` | Info | The start-time field files are listed but not read yet (the desktop app reads them as a job after a case opens): boundary conditions and field sizes aren't checked until they are |
| `field.object` | Info | The header's `object` is not the file's name: probably a copy (`T_old` saying `object T`). Errors in such a file are reported as Info |
| `bc.unknown` | Error | A `compressible::CFDHAM…` type that urbanMicroclimateFoam doesn't have, usually with a "did you mean" |
| `bc.version` | Error | An urbanMicroclimateFoam boundary condition that exists only in the solver for the other OpenFOAM version |

Only field files are checked: files whose class is a field (`volScalarField`,
`surfaceScalarField`, …). Data tables in a time directory, such as `0/air/Tambient` read by a
`tableFile`, are not, and neither are copies the solver never reads (`T~`, `T.orig`, `T.bak`,
`T.old`, …). A `type` or `patchType` written as a `$macro` is not judged. Quoted words
(`type "empty";`) read like plain ones, as in OpenFOAM.
Standard OpenFOAM types (`fixedValue`, `inletOutlet`, …) are not in the solver
catalog, so a misspelt one is not reported yet.

## Coupled regions

Regions exchange heat and moisture through `mapped*` patches. The partner comes from
`neighbourRegion`/`neighbourPatch` (OpenFOAM-12, which still reads the old names) or
`sampleRegion`/`samplePatch` (OpenFOAM-8).

| Code | Level | What it means |
|---|---|---|
| `coupling.region` | Error | The partner region is not one of the case's regions, or is empty (`neighbourRegion "";`: OpenFOAM stops reading the boundary file; next to an OpenFOAM-12 `coupleGroup` it is a `coupling.group` error). A patch without one couples within its own region |
| `coupling.group` | Error | An OpenFOAM-12 patch has a `coupleGroup` and also `neighbourRegion`, `neighbourPatch` (or the `sample*` names) or `samePatch` on (`true`, `yes`, `on` and the like, or a number other than 0): OpenFOAM-12 stops, it takes one or the other. OpenFOAM-8 takes a region and patch given over the group's when both are given (else both from the group). `mappedInternal` reads no `coupleGroup` and is checked by its region |
| `coupling.patch` | Error | The partner region has no patch of that name. Not checked for patches that use no patch there: `mappedInternal`, `sampleMode nearestCell`, `nearestOnlyCell` or `nearestFace`, or `samplePatch none` |
| `coupling.not-mutual` | Warning | The partner points back into this region, but at another patch. One-way sampling (vegetation reading the air's patches) is normal and not reported |

A patch with a `coupleGroup` finds its partner by group, so its region and patch names are not
checked further.

A meshing step names regions that only exist once the steps are put together, so coupling is
checked in solver cases only.

## What urbanMicroclimateFoam needs from regions and patches

The solver finds some regions, patches and files by name, and reads radiation and couples
regions through patches of particular types ([what a case needs](../case-requirements.md#regions)).
Most of these stop the run where the solver looks; a sky or surface mix-up runs, wrong, without a
word. Checked in solver cases.

| Code | Level | What it means |
|---|---|---|
| `case.fluid` | Warning | The case lists no fluid region, or more than one: urbanMicroclimateFoam cases have one, `air` |
| `case.air` | Error | The fluid region is not named `air`, and a fluid or vegetation region solves radiation with `viewFactorSky`, which looks up the mesh `air` |
| `case.ambient` | Error | A solid uses `CFDHAMsolidTemperatureCoupledMixed` or `…TransferCoeff`, and `0/air/Tambient` or `0/air/wambient` (or its `.gz`) is missing: the condition reads them by that path for the rain's temperature, whatever the fluid region is called. `0/air/rainTemp` takes their place, except for OpenFOAM-12's `CoupledMixed`, which looks for it at a path it never finds (`$FOAM_CASE` unexpanded) and always reads the two tables |
| `case.vegetation` | Error | The vegetation region is not named `vegetation` (the solid temperature conditions, `simplifiedVegetation` and `calcLAI` find it by that name), or there is more than one |
| `case.canopy` | Error | With `simplifiedVegetation`, the `vegetation` region has no `air_to_vegetation` patch (the trees' surface, found by name), or one the radiation takes as sky. The usual canopy types, both surfaces, are `mappedInternal` (OpenFOAM-12) and `mappedWall` (OpenFOAM-8) |
| `case.vegetation-patch` | Error | A solid temperature condition with `qrNbr` or `qsNbr` reads the radiation from the `vegetation` patch named like its partner patch in the air, and there is no such patch; or, in OpenFOAM-8, `simpleGrass` reads it from the `vegetation` patch named like each of its `grassPatches` (OpenFOAM-12 falls back to the air's) |
| `case.sky-surface` | Warning | With `viewFactorSky` in `vegetation`, a patch is a surface in the air and sky in `vegetation`, or the other way round. The radiation takes the wall types (`wall`, `mappedWall`, `mappedExtrudedWall` and `nonConformalMappedWall` in OpenFOAM-12; `wall`, `mappedWall`, `regionCoupledWall` and `mappedWallVariableThickness` in OpenFOAM-8) and, in OpenFOAM-12, `mappedInternal` as surfaces, every other patch as sky: the ground and buildings are surfaces, the domain's sides and top sky, so one of the two types is likely wrong |
| `case.material-zone` | Error | A material of a solid's `buildingMaterials` (`constant/<solid>/transportProperties`) has no cell zone of its `name` in that region's mesh (`cellZones`, which `topoSet` or `setSet` writes): the solver assigns each material to the cells of its zone and stops. Also a material's zone that lists a cell the region doesn't have (with the cell count known): the run fails there |
| `case.material-overlap` | Error | A cell is in the zones of two materials, a zone lists a cell twice, or a material is listed twice: the solver stops on a cell assigned twice |
| `case.material-cover` | Error | Cells of a solid are in no material's zone (how many, and the first): the solver stops unless every cell has a material. Zones no material names don't count. Judged when the cell count is known (the `owner` header's note), and every material has a plain name (not a `$macro` or `#calc`) and a zone |
| `case.vegetation-field` | Error | A solid temperature condition's `qrNbr` or `qsNbr` names a field the `vegetation` region doesn't have: the condition looks it up there and stops |
| `case.regions-entry` | Error | OpenFOAM-8: `constant/regionProperties` has no `fluid`, `solid` or `vegetation` entry: urbanMicroclimateFoam looks each up and stops without it, even when there are none (`vegetation ()` will do) |
| `case.table` | Error / Warning | A data table a model in use reads by file name is not there, or is one OpenFOAM's table reader stops on: a `FoamFile` header, times not strictly increasing, a row without a value (Error: the run stops); or it can't be read here (Warning: its times aren't checked). The tables: `constant/sunPosVector` (`directAndDiffuse`, `simplifiedVegetation`); `constant/LW` when it is there (OpenFOAM-12), else `0/air/Tambient`, and `0/air/cloudCover` when there (`viewFactorSky`); `0/air/rainTemp` when there, else `Tambient` and `wambient` (the solid temperature conditions; a missing one is `case.ambient`). A `.gz` counts |
| `case.table-span` | Warning | A table in use starts after the run's start time or ends before `endTime`: OpenFOAM holds its first or last value outside it (`outOfBounds clamp`, the default), so the sun or the weather stops changing |
| `case.cloud-cover` | Info | OpenFOAM-12: `0/air/cloudCover` is there, but `viewFactorSky` looks for it at `$FOAM_CASE/0/air/cloudCover` unexpanded, never finds it, and takes a cloud cover of 0 |
| `case.rain-temp` | Info | OpenFOAM-12: `0/air/rainTemp` is there, but `CFDHAMsolidTemperatureCoupledMixed` looks for it at `$FOAM_CASE/0/air/rainTemp` unexpanded, never finds it, and takes the rain's temperature from `Tambient` and `wambient` |
| `case.view-factors` | Warning | With `viewFactorSky`, radiating patches (a fixed-value `qr` with faces) have no entry, by name or quoted pattern, in the `viewFactorsDict` `faceAgglomerate` reads: its `-dict` in the case's scripts, else `system/viewFactorsDict` in OpenFOAM-12 (not the region's), `constant/<region>/viewFactorsDict` in OpenFOAM-8. It leaves them unagglomerated, every face its own, which makes `viewFactorsGen` and the run slow and big. Not judged when that dictionary isn't there yet (a script copying it in place before the step) |
| `case.qr-type` | Error | With `viewFactorSky`, a fixed-value `qr` other than `greyDiffusiveRadiationViewFactor` (a plain `fixedValue`): viewFactorSky takes every one as its own condition and stops |
| `bc.patch-type` | Error | A condition on a patch that can't carry it: urbanMicroclimateFoam's coupled conditions (`compressible::CFDHAM…`, apart from `…TransferCoeffInterior`) need a mapped patch (`mapped`, `mappedWall`, `mappedExtrudedWall`, `nonConformalMappedWall` in OpenFOAM-12; `mappedPatch`, `mappedWall`, `mappedWallVariableThickness` in OpenFOAM-8), `mappedLeafTemperature` a `mappedInternal` patch in OpenFOAM-12 (a mapped one in OpenFOAM-8). The run stops where the condition is built. Only entries that name the patch are checked, not patterns or groups |

The materials' zones come from the mesh the run reads (`constant/<solid>/polyMesh`, or a time
directory's), read with the start-time fields (the desktop app reads them after the case opens)
within the size limit for a field file (256 MB by default). Overlaps are found from the zones'
labels alone; a cell past the region's, and coverage, need the cell count the `owner` header
notes. Nothing is judged for a solid whose mesh is only decomposed (`processor*`) or a list of
materials given by a `$macro` or `#include`; and in a decomposed run the solver reads each
processor's zones, so zones changed with `topoSet -parallel` after `decomposePar` are not what
is checked.

## Solver types

The model types a region's dictionaries select are checked against the
[solver catalog](../solver-coverage.md) for the case's OpenFOAM version. This covers
`vegetationModel`, `grassModel`, `solarLoadModel`, the solar absorption and scattering
models, and `buildingMaterialModel`. They are checked where the solver reads them:
- the top level of `vegetationProperties`, `grassProperties` and `solarLoadProperties`;
- each entry of the `buildingMaterials ( { … } )` list in `transportProperties`.

These files sit directly in `constant/<region>/` (or `constant/`). Other files, such as
`vegetationProperties.orig` or a nested `alternatives { … }`, are left alone. A selector written
twice counts once, with its last value.

| Code | Level | What it means |
|---|---|---|
| `model.unknown` | Error | The solver has no such type. The message lists the ones it has, and the closest match. Only a Warning when `controlDict` loads extra `libs`, which may add it |
| `model.version` | Error | The type exists only in the solver for the other OpenFOAM version (for example `OSB` in an OpenFOAM-8 case) |

## Fields the solver reads

Every region needs the fields the solver reads for its kind of region, and the fields the
models selected there read. A missing one stops the run at the start. The list comes from the
solver source, per version ([Solver coverage](../solver-coverage.md#fields-read)), plus what
OpenFOAM itself reads for what the solver sets up:

| Region | Read by | Fields |
|---|---|---|
| Fluid | urbanMicroclimateFoam | `U`, `w`, `gcr`, `p_rgh` at the start time, `g` in `constant/<region>` |
| Fluid | OpenFOAM's thermophysics | `T`, `p` |
| Fluid | OpenFOAM's RAS or LES turbulence (`momentumTransport`) | `nut`, `alphat`, and the RAS model's own: `k` and `epsilon` (`kEpsilon`, `realizableKE`, `RNGkEpsilon`), `k` and `omega` (`kOmega`, `kOmegaSST`) |
| Fluid | vegetationModel `simplifiedVegetation` | `LAD`, always from `0`, whatever time the run starts from |
| Fluid | RAS model `porousrealizableKE` (the solver's) | `k`, `epsilon`; `LAD` from `0` (OpenFOAM-8) or `constant/<region>` (OpenFOAM-12) |
| Solid | urbanMicroclimateFoam | `Ts`, `ws`, `pc`, and `g` in `constant/<region>` |
| Vegetation | urbanMicroclimateFoam | `T` |
| Fluid, vegetation | radiation model `viewFactorSky` (`radiationProperties`) | `qr` |
| Fluid, vegetation | solar load model `directAndDiffuse` (`solarLoadProperties`) | `qs` |

Notes:
- Fields read only if present (`phi`, `Tl`, `Tg`) are not required.
- Files the radiation utilities write (`F`, `finalAgglom`, …) are covered by the
  [script checks](#scripts).
- A model can read different fields in each of its constructors. Only the constructors the
  solver builds it with count (it builds `solarLoadModel` from a field, so `directAndDiffuse`
  needs `qs`, not the `Qs` its dictionary constructor reads). A read in a member function,
  which may never run, is not required.

| Code | Level | What it means |
|---|---|---|
| `field.missing` | Error | A field the solver or a selected model reads is not where it is read from. Only a Warning in a decomposed case, whose parallel run reads `processor*/`. Fields read from the start time are not reported for a region that has none there (`region.no-fields`); those read from `0` or `constant/<region>` still are |

## Field sizes

A `nonuniform` `internalField` has one value per cell of a volume field (`vol…Field`), per
internal face of a surface field (`surface…Field`) and per point of a point field
(`point…Field`). OpenFOAM stops on any other length. The check compares the list's length
with the counts in the `owner` header of the mesh the run reads, which OpenFOAM writes there
(`nPoints:… nCells:… nFaces:… nInternalFaces:…`): the region's mesh in the latest time
directory up to the start time that has one (meshing without `-overwrite` writes one), else
the one in `constant`. A mesh without that note is not checked.

| Code | Level | What it means |
|---|---|---|
| `field.size` | Error | The `internalField` lists another number of values than the mesh has cells, internal faces or points: most often a field from another mesh (copied in, or left from before meshing again). Only a Warning in a decomposed case, whose parallel run reads `processor*/`, and Info in a copy (`field.object`) |

## Keywords the selected models need

The vegetation, grass, solar load and radiation model selected in a region's dictionary
(`vegetationProperties`, `grassProperties`, `solarLoadProperties`, `radiationProperties`)
reads its coefficients from `<Type>Coeffs` in the same file. The keywords it reads with
`lookup` whenever the solver builds it must be there. Those are the keywords read in the
constructors the solver uses, or in a function each of them calls, outside any condition (a
block run only on the master process counts: every run has one)
([Solver coverage](../solver-coverage.md#keywords-read-at-start)). For example,
`simplifiedVegetation` needs `a1`, `a2`, `a3`, `C`, `D0`, `H`, `kc`, `l`, `nEvapSides`, `Rg0`,
`Rl0` and `rsMin`, and `viewFactorSky` needs `smoothing` and `constantEmissivity`.

A dictionary whose entries can come from elsewhere (`#include`, `$macro`) or match by pattern
(`"a.*"`) is not judged.

| Code | Level | What it means |
|---|---|---|
| `keyword.missing` | Error | A keyword the selected model reads when it is built is not in its `<Type>Coeffs` dictionary (or that dictionary is not in the file) |

## Regions and run controls

| Code | Level | What it means |
|---|---|---|
| `region.no-mesh` | Warning | A region has no mesh in `constant/<region>/polyMesh` (not meshed yet, or the case is only decomposed) |
| `region.no-fields` | Error | A region of a solver case has no fields in the time directory the run starts from (for example `startFrom latestTime` and the latest time has only the solid regions). Only a Warning in a decomposed case, whose parallel run reads `processor*/` |
| `control.application` | Warning | `application` is not set in `controlDict` |
| `control.value` | Error | `startFrom` or `stopAt` has a value OpenFOAM doesn't know |
| `control.end-time` | Error | `endTime` is not after the start time, with `stopAt endTime` and `startFrom startTime` (or `firstTime`) |
| `control.finished` | Info | The run resumes from the latest time (`startFrom latestTime`, also OpenFOAM's default), which is already at `endTime`: it does nothing until `endTime` is raised |
| `control.blending` | Error | `blending` is on and `blendingCoeffs` lacks `dampingThickness`, `alphaCoeffU` or `alphaCoeffT`, or a fluid region with a mesh has no patch `west`, `east`, `north` or `south`: the blending layer looks them up by name, and the solver crashes as it starts |
| `control.step` | Error | `deltaT` or `writeInterval` is zero or negative, or `writeInterval` is below 1 with `writeControl timeStep` |
| `case.version` | Warning | The OpenFOAM version can't be told from the case, or the case has files for both (a partly ported case) |
| `case.note` | Warning / Info | What opening the case reported: files that didn't read, a missing start time, files the version ignores |

Values written as `$macros` are not judged.

## Scripts

The case's scripts (`Allprepare`, `Allrun`, `Allclean`, `*.sh` and batch job files) are read
as described in [The case workflow](workflow.md) and checked against the case and its
OpenFOAM version. Each problem names the script and line.

| Code | Level | What it means |
|---|---|---|
| `workflow.utility` | Error | A utility the case's OpenFOAM version doesn't have: `setSet` and `foamCleanPolyMesh` are not in OpenFOAM-12, `foamCleanCase` and `foamRun` not in OpenFOAM-8, `surfaceFeatureExtract` in neither (OpenFOAM-12 only prints that `surfaceFeatures` replaced it). Only a Warning inside an `if`, and for OpenFOAM-12 names that run their replacement (`simpleFoam` runs `foamRun -solver incompressibleFluid`, `postProcess` runs `foamPostProcess`) |
| `workflow.all-regions` | Error | `-allRegions` (decomposePar, reconstructPar) in OpenFOAM-12 without `regionSolvers` in `controlDict`, from which OpenFOAM-12 takes the region list, or in OpenFOAM-8 without `constant/regionProperties`. A Warning when `regionSolvers` names other regions than the case has |
| `workflow.np` | Error | `mpirun -np N` (or `runParallel`) starts another number of processes than the case is decomposed into. A Warning when `runParallel` has no `system/decomposeParDict` to take the count from |
| `workflow.ntasks` | Warning | A batch job asks for fewer tasks (`#SBATCH --ntasks`) than it starts processes |
| `workflow.decompose` | Warning | OpenFOAM-8: regions decomposed into different counts (`system/<r>/decomposeParDict`, which `decomposePar -region` reads) |
| `workflow.decomposed` | Warning | The processor directories are from another decomposition than `decomposeParDict` says |
| `workflow.calclai` | Error | `calcLAI` runs, and the case has no region named `vegetation`: calcLAI reads that region by name |
| `workflow.missing` | Warning | A file a step reads isn't there when the step runs: a copy's or move's source, or the dictionary the utility reads, where the version reads it (for example `system/<r>/topoSetDict`; OpenFOAM-8 `viewFactorsGen` reads `constant/<r>/viewFactorsDict`). Earlier copies, moves, removals and meshing steps are followed, `Allprepare` then `Allrun`. After a command whose effect isn't known, the rest of the script (and of the scripts after it) is not judged; steps in an `if`, or after a test and `&&`, are not judged. `blockMesh` also finds its dictionary in `constant/[<r>/]polyMesh/` |
| `workflow.overwrites` | Warning | `Allprepare` or `Allrun` copies one dictionary over another that differs: the copy is what the run uses, and edits to the other are lost each time the script runs. Info for `system/blockMeshDict` and `system/snappyHexMeshDict`, the working copies of the region variants |
| `workflow.shebang` | Warning | The first line is a broken `#!` line (`$#!/bin/sh`): the script runs only because a shell runs it itself |
| `workflow.custom` | Info | A step that doesn't fit the [workflow](workflow.md) |
| `workflow.not-needed` | Info | A step that fits but isn't needed |
| `workflow.description` | Warning | The [workflow description](workflow.md#the-workflow-description) (`system/umcfWorkflow`) has a key it doesn't know or a value it can't read, names a region the case doesn't have or leaves one out, gives a region another kind, names a patch its mesh doesn't have or a partner that isn't there, couples a patch to no partner, or is for another OpenFOAM version. Info for a mesh patch it leaves out, and for a patch without a role |
| `workflow.blocks` | Warning | A region's [blocks](workflow.md#blocks) in the description: the grid's problems (stations that don't increase, a span without cells or with a section blockMesh would give none, a `cyclic`, `nonConformal`, `mapped` or `processor` type in `types`, more than 10 000 names in a map, a dictionary too large to read back, a missing block outside the grid or listed twice, a whole layer missing, a face without a patch, a single face inside the mesh, too many blocks), a patch the region's `patches` don't list or whose role doesn't fit its side (the ground and top across the gravity of `constant/<region>/g`, else `constant/g`, else z up, said), blocks without a `mesh`, a region meshed from another's [background](workflow.md#background) that the scripts can't keep (that region not listed before it, not built by steps of its own starting with `blockMesh`, or a region named as the directory it is kept in) or that has blocks of its own its mesh doesn't read, or that doesn't list the patches of the background's blocks its mesh gets, a [box](workflow.md#box) without blocks, with a problem of its own (a surface name that isn't an STL file of `constant/triSurface`, a negative margin, a cell size not above 0) or around surfaces the case doesn't have, and a `blockMeshDict` that isn't there, doesn't load or isn't what the blocks make (edited by hand, written from other blocks, another patch type): `mesh.block` writes it, listing any type it changes and any patch it drops or adds, and refusing to change a wall or constraint type the call's `types` doesn't give, or to drop such a patch `dropPatches` doesn't name. The grid's problems: the first 20 of them all, then how many more; patches the description doesn't list, and patches whose role doesn't fit: 20 of each, then how many more |
| `workflow.snappy` | Warning | A region's [snappy entry](workflow.md#snappy) in the description: its own problems (a cutting surface without a level, distances whose levels grow away from the surface, a feature level on a compressed surface, a box without a length, names given twice, …), a solid region, a mesh that doesn't run snappyHexMesh, a surface the case doesn't have, cutting surfaces' patches the description doesn't list or that another surface or the blocks make too (those of the region whose background its mesh starts from), an inside point outside those blocks, on their sides or in a missing block (the blocks may have changed since `mesh.snappy` checked it), features asked for while the workflow doesn't run `surfaceFeatures`, a `snappyHexMeshDict` that isn't what the entry writes (missing, doesn't load, written from another entry, or edited by hand so that it holds something else than the entry: one of the case's own that holds what the entry does, as `workflow.import` read the entry from it, with the patch types the roles give, is an Info, counting the parts of it the entry can't hold), and a `system/surfaceFeaturesDict` that is missing, doesn't load, was written from other entries, or is the case's own and doesn't list a surface asking for features. The surfaces themselves are checked by `mesh.snappy` |
| `workflow.change-dictionary` | Warning | The `changeDictionaryDict` of a region whose steps run `changeDictionary`, against what [`workflow.dictionaries`](workflow.md#writing-the-dictionaries) writes from the patches' roles and partners: one that can't be written (a partner without a role, a partner region not described, a canopy with a partner or no air, a name that isn't a plain OpenFOAM word, or a region's that can't be a directory on every system), one missing or that doesn't load, one umcfGui wrote otherwise than it writes now (other roles or partners, another OpenFOAM version, or an older umcfGui), and the case's own where it differs, by the keys the version reads and only those given (`changeDictionary` merges a block into the mesh's patch, so a key left out keeps the mesh's value, not known before the mesh is made; a region or patch the version reads that is left out is said to be unconfirmed, in OpenFOAM-8 unless OpenFOAM-12's key stands in its place, said to be unread; a patch's block with a `~key`, which takes the key out of the mesh's patch, isn't compared, said so): a patch's type, or the region and patch it maps to (OpenFOAM-8 only `sampleRegion` and `samplePatch`, `neighbourRegion` or `neighbourPatch` in their place said to be unread; OpenFOAM-12 `neighbourRegion` and `neighbourPatch` where given, else the older two, which alone, the description's or not, are said to be unconfirmed, as OpenFOAM-12 reads the newer first and the mesh's patch keeps a newer one it has; OpenFOAM-12's `mappedInternal` reads no patch; OpenFOAM-8 stops on a patch other than `none` in a mode that samples none, `nearestCell`, `nearestOnlyCell` or `nearestFace`, with a `coupleGroup` too, and without a mode given the patch isn't compared; with a `coupleGroup`, OpenFOAM-8 compares the region and patch only when both are given (in `nearestCell` and `nearestOnlyCell` the region alone; `nearestFace` asks the group for a patch not given, refused), OpenFOAM-12 stops on a group given with either, and a partner named by the group alone isn't compared; OpenFOAM-12's `samePatch`, a switch (`true`, `yes`, `on` and the like) or a number other than 0, names the patch of the same name, refused with a patch named too (not compared then), and alone compared and, where it is the description's, said to be unconfirmed, as OpenFOAM-12 refuses it beside a `neighbourPatch`, which it writes on a mapped patch and the mesh's patch keeps, and one that isn't a switch (quoted, too) refused, the patch not compared then; a name that isn't a word, empty (`""`) or a dictionary, is said to be refused, for the keys the version reads, a group's too, and so is a type that is a dictionary), a sample mode OpenFOAM-8 hasn't or one sampling no patch against one sampling a patch, an OpenFOAM-12 `method` (or `sampleMode` read as it) it hasn't, a patch changed that the description doesn't map, a value in `boundary` (which `changeDictionary` adds to the mesh's `boundary` file), a `~patch` there, quoted or not (on which `changeDictionary` stops where the mesh has the patch, or, with a block for it after, writes the block in its place without its faces; neither compared); other methods and modes, the offsets and values given by a macro or directive aren't compared (nor, with an OpenFOAM-8 `sampleMode` from one, the `samplePatch`), a patch mapped only through a pattern or group is said not to be there, keys a patch's block brings in (`$common;`, `#include`) aren't seen, and of a patch given twice only the last is read (OpenFOAM merges them). The case's own that maps them as the description does is fine. Not checked while the description doesn't read whole |
| `workflow.create-patch` | Warning | Each `createPatchDict` the description's meshes and steps read (`system/<region>/createPatchDict` for `createPatch -region`, `system/createPatchDict` for the regions meshed with `createPatch` in `constant/polyMesh`), against what [`workflow.dictionaries`](workflow.md#the-createpatchdicts) writes from the patches made of others (`from`) and their roles or types: when they can't be written (a patch made with neither a role nor a type, or in a region running no `createPatch`, a region running it both in and after its mesh with patches to make, regions sharing `system/createPatchDict` that make other patches, or make them in another order, a name that isn't a plain word), one missing or that doesn't load (or, where the case has more files than umcfGui lists, or a directory couldn't be listed, not loaded and not known to be there), one umcfGui wrote otherwise than it writes now, and the case's own where it makes the patches otherwise: a patch not made there, made of a set or of other patches (or of both, in two items), of another type or of none (`patchInfo` without a `type`), one made there the description doesn't make, an item without a name or a `constructFrom` (at which `createPatch` stops), two made in the other order (or one given again around the other: `createPatch` gives a face to the last patch that takes it, and any two may take the same faces, through a shared source, a pattern or a patch group), the `patches` list or OpenFOAM-8's `pointSync` missing, which `createPatch` stops without, a `pointSync` that isn't a switch (a word or a number, not a quoted string), a `patches` list whose count isn't its items'. The sources are compared as their union, in any order; a name or type quoted or not is the same, and so is a source quoted that OpenFOAM doesn't take for a pattern; what a macro or directive gives isn't compared (an item holding one by its name only). Where the case's own holds what the description can't (a patch it doesn't make or gives twice, one made of a face set or of sources it can't hold, `patchInfo` entries besides the type or other keys of an item, a key given twice in an item or its `patchInfo`, a value from a macro or directive, a list that can't be read whole, another entry at its top or in its `FoamFile` header, OpenFOAM-8's `pointSync` not off), it says so, also where it shows no difference (what a macro or directive gives isn't compared), and to describe them with `workflow.patch` or mend the file, as `workflow.dictionaries` leaves it as it is. Not checked while the description doesn't read whole |
| `workflow.topo-set` | Warning | Each file that makes cell zones the description's steps and splits read (`system/<region>/topoSetDict` for `topoSet`, OpenFOAM-8's `setSet` batch, the `topoSetDict` a split region's `topoSet -dict` reads), against what [`workflow.dictionaries`](workflow.md#the-cell-zones) writes from the regions' `zones`: when they can't be written (a split from a region the description doesn't have, a split's file that the region's own steps read with other zones too, a zone that isn't right, one file for two regions' zones that differ or read both as a batch and a `topoSetDict`), one missing or that isn't read (or, where the case has more files than umcfGui lists, or a directory couldn't be listed, not read and not known to be there), one umcfGui wrote otherwise than it writes now, a `topoSetDict` of a header alone (which `topoSet` stops on; `workflow.dictionaries` with `replace` writes it), and the case's own where it makes the zones otherwise (a zone missing, not described, made of other cells, or in another order) or holds what the zones can't say (another action, source or option, a `cellSet` not followed by its zone, a macro or directive, …), or makes zones the region doesn't describe (a description from before it had zones, or with some of them), which `workflow.dictionaries` leaves as it is, as it does a file it wouldn't read back (one not directly in `system/` or a region's `system/<region>/`, a name it skips, or not inside the case); a zone that no file makes (a region's whose steps make none, but for those splits from it take out), a split's own file making other zones too, another file umcfGui writes at the path, a split by a zone the region it is split from doesn't describe, and a zone file on the path of another dictionary `workflow.dictionaries` writes. Not checked, and nothing said, while neither the description nor the case names the OpenFOAM version (`workflow.dictionaries` refuses such a description), nor while the description doesn't read whole |
| `workflow.view-factors` | Warning | The radiation region's `viewFactorsDict` (`constant/<region>/` in OpenFOAM-8, `system/<region>/` in OpenFOAM-12) against what [`workflow.dictionaries`](workflow.md#the-view-factors) writes from its patches' `viewFactors` (else their roles'): one that can't be written (a patch name that isn't plain), one missing (`faceAgglomerate` stops without it: OpenFOAM-8's reads this file when the scripts don't give it another (umcfGui's don't), OpenFOAM-12's when the scripts give it this file, as umcfGui's do; an OpenFOAM-12 script without `-dict` reads `system/viewFactorsDict` instead), not listed (a case too large to list, a directory that couldn't be listed) or that doesn't load, one umcfGui wrote that isn't what it writes now, and the case's own whose patches' numbers aren't the description's (named) or that can't be edited in place (a patch's entry that isn't a dictionary or holds a macro, a number that isn't plain (a macro, units), a patch with two entries or a number twice in its entry, a patch whose entry is a pattern such as `"roof.1"`, a macro or directive at the top such as `#include`, a patch without an entry of its own where a pattern may give it one); and another region's patches with `viewFactors`, which aren't read (radiation moved or taken out). A region not described, or without patches yet, is left to `workflow.dictionaries`' note. Not checked while the description doesn't read whole (a value it can't read, numbers out of range among them, shown under `workflow.description`; its other warnings there, such as a version that isn't the case's, don't stop it), and the dictionary isn't compared when neither the description nor the case gives the OpenFOAM version |
| `workflow.fields` | Warning | Each described region's start-time field files against its patches ([The fields](workflow.md#the-fields)): the described patches a file has no entry for, of their own or of a group, those [`workflow.dictionaries`](workflow.md#the-fields) gives one where it can (another patch's of the role and kind of patch copied, the role's when the file has none, a constraint type its own; the command's notes name those whose role's entries can't be copied, which the check, reading no more of an entry than its type and data lists, doesn't always tell), and the others with why: no role, a name that isn't plain, a type pairing its faces with others' (`cyclic`), no entry the role can be given in that field, a role's entry taking a nonuniform `internalField`, a coupled condition for a patch neither mapped nor with a partner that the region's `changeDictionary` step makes mapped, a wall function for a patch that isn't a wall, or the other patches of the role holding entries that can't be copied (`timeVaryingMapped…`, data lists, an entry given twice, one without a `type`); and, in a meshed region, entries of patches neither described nor in the mesh (named, not taken out). One line per file. Not checked for an editor's backup (`T~`), a file larger than the fields were read with (the command still edits one up to 1 MiB), a region with `0.orig/<region>` (which `workflow.dictionaries` edits and the scripts copy to the start time), while the fields aren't read, or while the description doesn't read whole; a file whose entries by pattern, `#include` or `$macro` may give a patch one has its patches without an entry passed over (`bc.missing` says what it can), its entries neither described nor meshed still named |
| `workflow.split` | Warning | A region [split](workflow.md#split) from another by a cell zone: from a region the description doesn't list, lists after it or doesn't build; a zone not named (no script splits it), or that its `topoSetDict` doesn't make, a `topoSetDict` that makes other zones too (they would be split off as well; no script splits it) or whose zones can't be told (`#include`, a macro), or a dictionary the case doesn't have; a zone or `region1` named as a region (the split's clean-up would remove that region's directories), a region named `region` and a number (as `splitMeshRegions` names the parts outside the zone) |

## Finite-volume constraints and pressure limits (OpenFOAM-12)

| Code | Level | What it means |
|---|---|---|
| `fv.options-ignored` | Warning | A region has both `fvConstraints` and `fvOptions`: OpenFOAM-12 reads `fvOptions` only when there is no `fvConstraints`, so its constraints (a `limitTemperature`, say) don't apply |
| `fv.limit-pressure` | Warning | A `limitPressure` constraint: urbanMicroclimateFoam (commit `5da4b3a`) constrains the `p_rgh` equation and `U`, never `p`, so it has no effect |
| `control.pressure-limits` | Error | `SIMPLE` in a fluid region's `fvSolution` has `pMin`, `pMax`, `pMinFactor`, `pMaxFactor`, `rhoMin` or `rhoMax`: OpenFOAM-12 stops and asks for them in `fvConstraints` |

## Tested on

The check runs on the local reference cases: the Hong Kong project's meshing chain and runs,
the 3×3 test cases and the large parallel cases, in OpenFOAM-8 and 12. These cases ran, so
every error there must be real. Those found:
- the solid-initialisation run of the Hong Kong project starts from its latest time, which
  has no `air` fields, so running it again would fail;
- a 3×3 case ported to OpenFOAM-12 ends its `Allrun` with `reconstructPar -allRegions` and
  has no `regionSolvers`; its `fvConstraints` also hides the `fvOptions` with the air's
  temperature limit;
- the large 3×3 cases (OpenFOAM-12) clean with `foamCleanPolyMesh`, which OpenFOAM-12 doesn't
  have.
