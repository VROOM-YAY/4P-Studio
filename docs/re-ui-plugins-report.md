# FL Studio 2026 — UI, Built-in Plugins, Assets & Formats Reverse Engineering Report

> **Target Installation:** `C:\Program Files\Image-Line\FL Studio 2026`  
> **Scope Owner:** `@re-assets` (Plugins, Shared DSP/Rendering DLLs, UI Modules, Themes/Artwork, Formats & Clean BandLab-Style UI Mapping)  
> **Safety & Method:** Purely static analysis via Reverse Engineer Anything (`REA 6.9.0` CLI) and read-only binary/text inspection. No FL Studio binaries were executed, no licensing/DRM components were probed or altered, and no files were modified in the target installation.

---

## 1. Executive Summary & Evidence Discipline

FL Studio 2026 ships **51 Generator plugin folders**, **90 Effect plugin folders**, **24 shared runtime DLLs**, **4 host-built-in channel types** (`Sampler`, `Audio Clip`, `Automation Clip`, `Layer`), and **10,000+ static configuration, theme, artwork, preset, and score files**. Static PE inspection via REA and direct inspection of shipped assets establish four critical architectural takeaways for a clean native Rust rebuild:

1. **Four Distinct Plugin/Engine ABI Patterns:** Most built-in plugins compile the Delphi VCL UI and DSP together behind `CreatePlugInstance` (`dll_name = FruityPlug_x64.dll`), whereas modern plugins (`3x Osc`, `FLEX`, `Fruity Delay 3`, `Fruity Slicer 2`, and 22 others) decouple a Delphi host shim DLL from an isolated DSP `engine_x64.dll` / `engineV2_x64.dll` (ranging from a pure `KERNEL32.dll`-only C `dispatch` engine in `3x Osc` to VST2 `AEffect` + `OPENGL32.dll`/`d3d9.dll` engines in `Fruity Delay 3` and `FLEX`).
2. **Vector-First Modern UI Over Legacy Bitmap Surfaces:** Modern UI surfaces render through `Shared\Blend2D.dll` (exposing an AGG-compatible `AggCreateInstance` API), `Shared\ILSvg_x64.dll` (`svgCreate`/`svgDestroy`/`svgRender`), `Shared\freetype_x64.dll`, three custom TrueType icon/cursor/logo `.ilfont` fonts (`ILGlyphsEx.ilfont`, `ILCursors.ilfont`, `ILLogos.ilfont`), and declarative Delphi DFM `.ilcontrol` vector widget definitions (`116` files), while 7 older plugins still ship `148` legacy `.tga` textures.
3. **Structured Binary & Plain-Text Data Ecosystem Without Local SQLite DBs:** There are **zero** `.db`, `.sqlite`, or `.sqlite3` files in the installation directory. Presets (`.fst`), projects (`.flp`), and scores (`.fsc`) share a single tagged-length-value (`FLhd` + `FLdt`) binary container format whose note arrays (`id=224`) and host parameter namespaces (`REC_*` in `midi.py`) expose the exact channel, pattern, mixer (128 tracks x 64 slots, 8-band EQ, 512 sends), and playlist data model.
4. **High Floating-Window Complexity Ready for BandLab-Style Consolidation:** FL Studio's workflow spans 9 discrete top-level window IDs (`widMixer=0` through `widPluginPicker=8`) plus arbitrary floating plugin windows and customizable 1-row/2-row `.tpr` toolbars. All underlying workflow power (Step Sequencer, Piano Roll, Playlist Clips, Mixer Routing/EQ/Inserts, Browser) maps cleanly into a clutter-free 4-zone docked BandLab-style dark studio shell without losing FL's pattern-first speed.

### 1.1 Verification Discipline & Tooling Limitations

Every technical claim in this report is classified under one of three labels:
- **OBSERVED:** Directly verified in REA 6.9.0 JSON evidence bundles under [`docs/rea-evidence/assets/`](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets) or directly read from shipped text/binary files under `C:\Program Files\Image-Line\FL Studio 2026`.
- **INFERRED:** Architectural or functional conclusions deduced from observed exports, imports, RCDATA form names, preset schemas, `.fst` binary layouts, and host Python SDK constants.
- **UNKNOWN:** Internal closed-source Delphi/C++ vtable parameter schemas, undocumented binary `id=213` plugin state fields, exact proprietary DSP equations inside compiled engines, and the full host-internal keyboard shortcut map (requires Ghidra/IDA disassembly or dynamic execution, neither of which is used here).

**REA 6.9.0 Tooling Scope & Limitations Observed:**
- `rea inspect-sqlite-database`: Not applicable (`0` `.db`/`.sqlite`/`.sqlite3` files exist in `C:\Program Files\Image-Line\FL Studio 2026`, verified across root, `Plugins\Fruity\Generators\FLEX`, `Data\Patches\Packs\FLEX`, and `Help`).
- `rea inspect-artifact`: Succeeded completely on `Shared\Python\python312.zip` (`600` entries, `source_complete: true`), and returned `code: "target_unavailable"`, `category: "unsupported_target"`, `reason: "unsupported binary format"` when run on `Data\Patches\Packs\FLEX\Packs\Core Synths.flex2pack`.
- `rea inspect-pe-exports` / `inspect-pe-imports` / `inspect-pe-resources`: Successfully analyzed 27 DLL targets across core generators, effects, split engines, and shared DSP/rendering libraries. PE import/export inspection establishes static linkage and declared entrypoints only; runtime `LoadLibrary`/`GetProcAddress` loading (e.g., how `Reeverb2_x64.dll` or host `FLEngine` loads shared DLLs) cannot be proved from static IAT tables alone.

### 1.2 REA 6.9.0 Evidence Registry (`docs\rea-evidence\assets\`)

All **58 JSON files** generated in [`docs/rea-evidence/assets/`](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets) were parsed and verified against disk targets:

| Target Artifact (relative to `FL Studio 2026\`) | Target Bytes | Target `sha256` | Operation | Evidence File | REA `evidence_id` |
|---|---|---|---|---|---|
| `Plugins\Fruity\Generators\3x Osc\3x Osc_x64.dll` | 4,348,928 | `5d84d5ad2d8461edd43070d9a8a1147e8e8c308815ad8c91862533440d89dff2` | exports | [3xOsc_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/3xOsc_x64.exports.json) | `ev_799c494b1325740a7d61a7444bcad9798cfa4a156de37b7810d71666f3ac60bd` |
| `Plugins\Fruity\Generators\3x Osc\3x Osc_x64.dll` | 4,348,928 | `5d84d5ad2d8461edd43070d9a8a1147e8e8c308815ad8c91862533440d89dff2` | imports | [3xOsc_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/3xOsc_x64.imports.json) | `ev_f4d5c34a36eba1a7a2a6e26301f3953512cced4c333fa26eaa365dbed15a7858` |
| `Plugins\Fruity\Generators\3x Osc\3x Osc_x64.dll` | 4,348,928 | `5d84d5ad2d8461edd43070d9a8a1147e8e8c308815ad8c91862533440d89dff2` | resources | [3xOsc_x64.resources.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/3xOsc_x64.resources.json) | `ev_cba7e9c2461b6f81d66d5fafc7f1e422eb000c6cecfe6f28d1f74f7af927d2d9` |
| `Plugins\Fruity\Generators\3x Osc\engine_x64.dll` | 221,696 | `80dc8bdc67dd2b005313bb4a0532b41c3a9dd886dd50ca1a3ebb52eaeadfc0b3` | exports | [3xOsc_engine_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/3xOsc_engine_x64.exports.json) | `ev_90bb8c6238ef086875f7692edaceb549e4352ff6369f56336abbb440c5687b24` |
| `Plugins\Fruity\Generators\3x Osc\engine_x64.dll` | 221,696 | `80dc8bdc67dd2b005313bb4a0532b41c3a9dd886dd50ca1a3ebb52eaeadfc0b3` | imports | [3xOsc_engine_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/3xOsc_engine_x64.imports.json) | `ev_8010fd16667212c90e82e6d7f37f02d387408c93b358107847179c1dca6ba7d0` |
| `Plugins\Fruity\Generators\FLEX\FLEX_x64.dll` | 5,194,752 | `76acd4ab902a041c8cdd29826736b1d00f0e02e0a822b36fb04667cecf433650` | exports | [FLEX_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FLEX_x64.exports.json) | `ev_8155c888afeab68d11319a0e8ac116a4bbb20dbed5bc31c2cc5bc15c14e8e973` |
| `Plugins\Fruity\Generators\FLEX\FLEX_x64.dll` | 5,194,752 | `76acd4ab902a041c8cdd29826736b1d00f0e02e0a822b36fb04667cecf433650` | imports | [FLEX_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FLEX_x64.imports.json) | `ev_9e9af35df347e7b5d5098b09461dfcf05d3a7b4b9587275b6da90ee8c7757fd0` |
| `Plugins\Fruity\Generators\FLEX\engineV2_x64.dll` | 8,119,808 | `4c254e11656965fe10af845200671cc20324ae23ff4b54a7a4e438e139c55e42` | exports | [FLEX_engineV2_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FLEX_engineV2_x64.exports.json) | `ev_37d8c90afaf45993d81bd00ffe5d9edc4ff7ecd2dbed9cc6ec985c76dde7fb2f` |
| `Plugins\Fruity\Generators\FLEX\engineV2_x64.dll` | 8,119,808 | `4c254e11656965fe10af845200671cc20324ae23ff4b54a7a4e438e139c55e42` | imports | [FLEX_engineV2_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FLEX_engineV2_x64.imports.json) | `ev_d14d9a84e5250e3f17b5413718c39974f60cb9788d5d426e22ea6b234d794aab` |
| `Plugins\Fruity\Generators\FPC\FPC_x64.dll` | 6,067,200 | `5990885c6dbf02a6be2e75101a899b8b496846705b8dab5c2dce01bfb9586f04` | exports | [FPC_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FPC_x64.exports.json) | `ev_77a8f7155bc4ddd38f9bf4d6951394ba5185036af56a03400f5e3657f0a88e25` |
| `Plugins\Fruity\Generators\FPC\FPC_x64.dll` | 6,067,200 | `5990885c6dbf02a6be2e75101a899b8b496846705b8dab5c2dce01bfb9586f04` | imports | [FPC_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FPC_x64.imports.json) | `ev_ceaccefb78a3551fc636f3cf08658a4e4f32c25e82da71b77632305cb15efe04` |
| `Plugins\Fruity\Generators\FPC\FPC_x64.dll` | 6,067,200 | `5990885c6dbf02a6be2e75101a899b8b496846705b8dab5c2dce01bfb9586f04` | resources | [FPC_x64.resources.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FPC_x64.resources.json) | `ev_6c86159c568a23a4102b5683760679daba9764281065ff7b29afcea1ee62b391` |
| `Plugins\Fruity\Generators\DirectWave\DirectWave_x64.dll` | 1,120,256 | `3432775dd4e06b333fb04f210d834fb02d91932d702a3699b4c180501a746570` | exports | [DirectWave_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/DirectWave_x64.exports.json) | `ev_304170d9fa14312fa91df772ca85847f08893c9ceea456917089c1953a8f49d0` |
| `Plugins\Fruity\Generators\DirectWave\DirectWave_x64.dll` | 1,120,256 | `3432775dd4e06b333fb04f210d834fb02d91932d702a3699b4c180501a746570` | imports | [DirectWave_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/DirectWave_x64.imports.json) | `ev_124805fcc7c5ebcb45e7e127bff6d21b0ec6559c7f4a6bc1f6bf05497975652d` |
| `Plugins\Fruity\Generators\Sytrus\Sytrus_x64.dll` | 6,269,440 | `d52a97c55e36c2457305ce4f2d6eed08aabd12dbec02c9f5f55ce8788e944f15` | exports | [Sytrus_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Sytrus_x64.exports.json) | `ev_429fdf47c4aaa02011166a8af189dc7e26f49f43db87e716a6b082f986bf36c7` |
| `Plugins\Fruity\Generators\Sytrus\Sytrus_x64.dll` | 6,269,440 | `d52a97c55e36c2457305ce4f2d6eed08aabd12dbec02c9f5f55ce8788e944f15` | imports | [Sytrus_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Sytrus_x64.imports.json) | `ev_690c1e3a32163d4a75a02c91d5d8638c5133593a97c929ab7324146659974c61` |
| `Plugins\Fruity\Generators\Fruity Slicer 2\Fruity Slicer 2_x64.dll` | 5,930,496 | `c0c7375f7d2064b35ef4cce41f8848c2f2b991f29507da1855a946774d22e15d` | exports | [Slicer2_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Slicer2_x64.exports.json) | `ev_5a44c9419169e9422b10bb230c86612cf788b9a53d5c4efbc4f7da382382a7de` |
| `Plugins\Fruity\Generators\Fruity Slicer 2\Fruity Slicer 2_x64.dll` | 5,930,496 | `c0c7375f7d2064b35ef4cce41f8848c2f2b991f29507da1855a946774d22e15d` | imports | [Slicer2_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Slicer2_x64.imports.json) | `ev_d1c6fabbbb399441f369fab2d8ec6598aa231726efe68e72c3d72d07ca3c3f3b` |
| `Plugins\Fruity\Generators\Fruity Slicer 2\engine_x64.dll` | 2,738,176 | `c1399d0b11e5ba72150ee9c44e4e2c620e36d1d8c7be4b7d12095c8c0d3a4ab4` | exports | [Slicer2_engine_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Slicer2_engine_x64.exports.json) | `ev_b03ada9e18ceab27af2bd1e3ee3c3bf96ecf6bda3560c38c851f35f9d40291fe` |
| `Plugins\Fruity\Generators\Fruity Slicer 2\engine_x64.dll` | 2,738,176 | `c1399d0b11e5ba72150ee9c44e4e2c620e36d1d8c7be4b7d12095c8c0d3a4ab4` | imports | [Slicer2_engine_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Slicer2_engine_x64.imports.json) | `ev_0b24449f6db4f7465e3cf6a64c7e9faa736adf25d19dcb6b06bb497eb7950a7c` |
| `Plugins\Fruity\Generators\Fruity Wrapper\Fruity Wrapper_x64.dll` | 5,998,080 | `fa5a2f6fbccfc42d3382627887228e9cc8f702a676de284cf6b3eeeb0686d2e7` | exports | [FruityWrapper_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FruityWrapper_x64.exports.json) | `ev_7deb93803d8d6b8d2d93bc5fb4c8655f9d2636558cfc2cf60d842ffc6095cd9e` |
| `Plugins\Fruity\Generators\Fruity Wrapper\Fruity Wrapper_x64.dll` | 5,998,080 | `fa5a2f6fbccfc42d3382627887228e9cc8f702a676de284cf6b3eeeb0686d2e7` | imports | [FruityWrapper_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/FruityWrapper_x64.imports.json) | `ev_6eab550fa7ef0b4463012a840b790999210651ac153abf72a0b333f66a096dd1` |
| `Plugins\Fruity\Effects\Fruity Parametric EQ 2\Fruity Parametric EQ 2_x64.dll` | 4,036,608 | `871b83968e306bbd567153c774e4722a69db7fcd74c5c2969474ef287b5254f4` | exports | [PEQ2_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/PEQ2_x64.exports.json) | `ev_1fa59552c8b86ad49cb36368f475aa9ab618ccd1ef050f57bd90c3ea093eb252` |
| `Plugins\Fruity\Effects\Fruity Parametric EQ 2\Fruity Parametric EQ 2_x64.dll` | 4,036,608 | `871b83968e306bbd567153c774e4722a69db7fcd74c5c2969474ef287b5254f4` | imports | [PEQ2_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/PEQ2_x64.imports.json) | `ev_85792c694444ce5f51717c566d2653095cffac69df526067f63e443310d10e89` |
| `Plugins\Fruity\Effects\Fruity Parametric EQ 2\Fruity Parametric EQ 2_x64.dll` | 4,036,608 | `871b83968e306bbd567153c774e4722a69db7fcd74c5c2969474ef287b5254f4` | resources | [PEQ2_x64.resources.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/PEQ2_x64.resources.json) | `ev_9ed8eb660cf435307b12cc519c324557ebab9eabf0c75a0dca807fd56931809f` |
| `Plugins\Fruity\Effects\Fruity Reeverb 2\Fruity Reeverb 2_x64.dll` | 3,831,808 | `bc24b17d920652e9ff848fff3f1193b7fb771d148290986ec2b653fc0af897a1` | exports | [Reeverb2_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Reeverb2_x64.exports.json) | `ev_b6e16ce1e5887d6acf8b24265543c43a583194a710fc88770cb382eeb56e1dd4` |
| `Plugins\Fruity\Effects\Fruity Reeverb 2\Fruity Reeverb 2_x64.dll` | 3,831,808 | `bc24b17d920652e9ff848fff3f1193b7fb771d148290986ec2b653fc0af897a1` | imports | [Reeverb2_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Reeverb2_x64.imports.json) | `ev_3d120007b93a9379c2a5470ceaabc9170b4e61d0ca8b899f43a94cb82145f665` |
| `Plugins\Fruity\Effects\Fruity Reeverb 2\Fruity Reeverb 2_x64.dll` | 3,831,808 | `bc24b17d920652e9ff848fff3f1193b7fb771d148290986ec2b653fc0af897a1` | resources | [Reeverb2_x64.resources.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Reeverb2_x64.resources.json) | `ev_5ab1707ea5cc7c6af6a6851b0dc24b3deb885f92b70e8bceb155951910db5ce6` |
| `Plugins\Fruity\Effects\Fruity Limiter\Fruity Limiter_x64.dll` | 3,868,160 | `ed81447b31db7e5085c33c039f198483af71a353c481e85272d09d48e038b082` | exports | [Limiter_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Limiter_x64.exports.json) | `ev_71f1990cb5e98991d632af740d66d94609eedbb5f3f443a74cb5f2bfbd32b719` |
| `Plugins\Fruity\Effects\Fruity Limiter\Fruity Limiter_x64.dll` | 3,868,160 | `ed81447b31db7e5085c33c039f198483af71a353c481e85272d09d48e038b082` | imports | [Limiter_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Limiter_x64.imports.json) | `ev_d6d6be344db435b4879cc79eddce815a23849f24bbcbc7e09726cea7881eaa31` |
| `Plugins\Fruity\Effects\Fruity Limiter\Fruity Limiter_x64.dll` | 3,868,160 | `ed81447b31db7e5085c33c039f198483af71a353c481e85272d09d48e038b082` | resources | [Limiter_x64.resources.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Limiter_x64.resources.json) | `ev_475beb6f892ec94f738d7927a72edfa0c4bff14ffc0e899ef46a3a809063ec5a` |
| `Plugins\Fruity\Effects\Fruity Delay\Fruity Delay_x64.dll` | 3,773,440 | `7b4b80665b4e52e21c4b23ae5c2b3e8bb2492764aa69f76472efe4c72464caa9` | exports | [Delay1_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay1_x64.exports.json) | `ev_77f620e5e1da472b420a990e4e431baf8d4d010564013023302bb2fed3456b4e` |
| `Plugins\Fruity\Effects\Fruity Delay\Fruity Delay_x64.dll` | 3,773,440 | `7b4b80665b4e52e21c4b23ae5c2b3e8bb2492764aa69f76472efe4c72464caa9` | imports | [Delay1_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay1_x64.imports.json) | `ev_bda1a0b0886d294f1c160da0518782f24a8d6bef4e4529d3a41ec93149b7c250` |
| `Plugins\Fruity\Effects\Fruity Delay 2\Fruity Delay 2_x64.dll` | 3,731,968 | `d9a7674dca16cd95078b69aed7d68c56614598868a329d2bcfaabe0ec7a6f93d` | exports | [Delay2_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay2_x64.exports.json) | `ev_92e7d564256a65eeb429e5c226b0087a628ac8f93a3753fa65977c2f0c655d47` |
| `Plugins\Fruity\Effects\Fruity Delay 2\Fruity Delay 2_x64.dll` | 3,731,968 | `d9a7674dca16cd95078b69aed7d68c56614598868a329d2bcfaabe0ec7a6f93d` | imports | [Delay2_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay2_x64.imports.json) | `ev_308134253e45224f8499db06500e80448edea1bf08a4312b68ffd65ef947c1ed` |
| `Plugins\Fruity\Effects\Fruity Delay 3\Fruity Delay 3_x64.dll` | 3,939,328 | `b9d64b0918460d1a8c06ef48127e4d4d0c344b0459cfb33fd0b4e9e537cbfbd1` | exports | [Delay3_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay3_x64.exports.json) | `ev_fc44b9984ddffc7584205c68228b296e9826a2f1558786a26a44ac54b0838247` |
| `Plugins\Fruity\Effects\Fruity Delay 3\Fruity Delay 3_x64.dll` | 3,939,328 | `b9d64b0918460d1a8c06ef48127e4d4d0c344b0459cfb33fd0b4e9e537cbfbd1` | imports | [Delay3_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay3_x64.imports.json) | `ev_87c6e016346b3ef26dcfb5c2ecddb53d8e098a9dc716ae833b6c23c135c858cd` |
| `Plugins\Fruity\Effects\Fruity Delay 3\engine_x64.dll` | 1,195,008 | `0b05f78f4fb18f7afceb39f8dc439fbe31477d4d7e2389e0167bdf1cd7828891` | exports | [Delay3_engine_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay3_engine_x64.exports.json) | `ev_32ed34a785666edc5cb8b3131b53da80d37747f1ef1ecec42942a54a8611e524` |
| `Plugins\Fruity\Effects\Fruity Delay 3\engine_x64.dll` | 1,195,008 | `0b05f78f4fb18f7afceb39f8dc439fbe31477d4d7e2389e0167bdf1cd7828891` | imports | [Delay3_engine_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Delay3_engine_x64.imports.json) | `ev_036de1b445642da0a0a0a1b09be36e4d5ff4376c9b960be52ee2fce0230dacf8` |
| `Plugins\Fruity\Effects\Edison\Edison_x64.dll` | 6,223,360 | `928d44873da7c2fb1ab4fb535e14fa28ac92ef79a72ab59b76d1b5ebe0fe89bb` | exports | [Edison_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Edison_x64.exports.json) | `ev_266a85177f5f17582ff1b1e49fd2b934d5880011dc9c7b34a19475e4c50c359d` |
| `Plugins\Fruity\Effects\Edison\Edison_x64.dll` | 6,223,360 | `928d44873da7c2fb1ab4fb535e14fa28ac92ef79a72ab59b76d1b5ebe0fe89bb` | imports | [Edison_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Edison_x64.imports.json) | `ev_a16c24a5479779ee2534310b9e8ab5960d68c6e44a1fb750eeb72e10c972b7c6` |
| `Plugins\Fruity\Effects\Maximus\Maximus_x64.dll` | 5,904,384 | `acc7affbe4d070ce8b71c13de79f267dd1b257f4207a61a733388a6aec1abdc1` | exports | [Maximus_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Maximus_x64.exports.json) | `ev_97243fc81e329173a74ab9498c7789c971674787f2cfcb62049da7544c112bd5` |
| `Plugins\Fruity\Effects\Maximus\Maximus_x64.dll` | 5,904,384 | `acc7affbe4d070ce8b71c13de79f267dd1b257f4207a61a733388a6aec1abdc1` | imports | [Maximus_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Maximus_x64.imports.json) | `ev_475e1a9f2fb1b1d8ee95f2d56aa5ab7decc192d35dd00a237fa2b7725f7fc9d4` |
| `Shared\Reverb_x64.dll` | 492,544 | `9881ff2ccd74227e454a3d5f1912568f4336abe06e68f3693162aa4d251c969f` | exports | [Shared_Reverb_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_Reverb_x64.exports.json) | `ev_1e2dc3c853607339a8a570293b66ac74c264b14b7ae138c9ba242bcced1cacf1` |
| `Shared\Reverb_x64.dll` | 492,544 | `9881ff2ccd74227e454a3d5f1912568f4336abe06e68f3693162aa4d251c969f` | imports | [Shared_Reverb_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_Reverb_x64.imports.json) | `ev_5362438cb5164eba9ecbc1f00f36240fc11d98d1f7cbb36bc32cc587d3abf99c` |
| `Shared\ildsp_x64.dll` | 4,197,376 | `b96354e1ee4f096208432e9a31fd9838c9cc5cf36d4ac078f9cf5c94faaf1760` | exports | [Shared_ildsp_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_ildsp_x64.exports.json) | `ev_edaec0a755cb162bb19baea3a285ffd196aa99924d579e7960540bb9dc757556` |
| `Shared\ildsp_x64.dll` | 4,197,376 | `b96354e1ee4f096208432e9a31fd9838c9cc5cf36d4ac078f9cf5c94faaf1760` | imports | [Shared_ildsp_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_ildsp_x64.imports.json) | `ev_0b4a0ccbd9d598440bb1aae9ff191cc48794bcca9e75fe30cd2ff3b51d4846a9` |
| `Shared\DirectWaveCtEngine_x64.dll` | 4,788,736 | `db3b10dc9a9a8b57d17b495c7bf3f298acde4e0cd0c235c4fe41a3a4fc396384` | exports | [Shared_DirectWaveCtEngine_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_DirectWaveCtEngine_x64.exports.json) | `ev_d613ee775c35190093f131c0e0fb7369b89e282097cc4b2509ad812879c7871b` |
| `Shared\DirectWaveCtEngine_x64.dll` | 4,788,736 | `db3b10dc9a9a8b57d17b495c7bf3f298acde4e0cd0c235c4fe41a3a4fc396384` | imports | [Shared_DirectWaveCtEngine_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_DirectWaveCtEngine_x64.imports.json) | `ev_14302b8fbb39c1dab9831bb310b080605a2140dd0f1af6ed9113bb55c6b229fd` |
| `Shared\SG_x64.dll` | 5,892,096 | `ad567e65e2aac8314d23f2322f4d17e1b5529a09f64c43d596189582f006f6ac` | exports | [Shared_SG_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_SG_x64.exports.json) | `ev_0745458ebae9595cd0119abc5c54c92549cc05f9f8258d6b36c5596d6ec6aaf1` |
| `Shared\dsp_ippv2_x64.dll` | 39,942,656 | `4dbb9e954f5cc3c83e7d40872a7d616d5e6fb6280b3d377260c9438ae551e0d4` | exports | [Shared_dsp_ippv2_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_dsp_ippv2_x64.exports.json) | `ev_7bba2f658db2d2a378b76122bb8d14ad7f1c573dc53b86a984e3832100169420` |
| `Shared\ILSvg_x64.dll` | 1,504,256 | `92f76fefa88a8a70446492dc755324d2338bf382e11518e6f17d798f11342ba0` | exports | [Shared_ILSvg_x64.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_ILSvg_x64.exports.json) | `ev_a594be20de19e037221c543d5e4ae371d576c653e64c73cfe069efd0a21eb0f6` |
| `Shared\ILSvg_x64.dll` | 1,504,256 | `92f76fefa88a8a70446492dc755324d2338bf382e11518e6f17d798f11342ba0` | imports | [Shared_ILSvg_x64.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_ILSvg_x64.imports.json) | `ev_8ed78b2fbced146b3edd08cb74f2d4f9bc5380a2c7cb0e44866e80b97e92f71f` |
| `Shared\Blend2D.dll` | 2,065,920 | `66634d24412084b7541b4b27a11be8b0f4cb90d844c87e1ee5e5c3ecd66066c7` | exports | [Shared_Blend2D.exports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_Blend2D.exports.json) | `ev_7cbefb59fc7f8323ca32a397fcf6fc21456d24163882b51c3cb14af250778508` |
| `Shared\Blend2D.dll` | 2,065,920 | `66634d24412084b7541b4b27a11be8b0f4cb90d844c87e1ee5e5c3ecd66066c7` | imports | [Shared_Blend2D.imports.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/Shared_Blend2D.imports.json) | `ev_ecb3033bcd8f8199e6f6c90ab30d9d573579f20adcc5144ea9413ae270b7a8c7` |
| `Shared\Python\python312.zip` | 3,814,526 | `e9d481503db1bf19e3f72177da6996e1b8bc5bb0628de29d9bedc0051b111975` | artifact summary / bundle | [python312.zip.artifact.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/python312.zip.artifact.json) / [python312.zip.full.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/python312.zip.full.json) | `ev_7ba6a4f9c1c2ceea54d3dbae5338453bf4896f992108cf25cf026fc65f1974aa` (parent `ev_bcf20c4f8c3491300eb2723892e5c4dca09ffb823715c173bc880c0112138408`, inventory `ev_dd1a645bb7eb026d25ef1705b427fed2e89d2ab0dc1bf11fbda6656129752467`) |
| `Data\Patches\Packs\FLEX\Packs\Core Synths.flex2pack` | 4,513,468 | — | artifact (rejected) | [CoreSynths.flex2pack.artifact.json](file:///C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/docs/rea-evidence/assets/CoreSynths.flex2pack.artifact.json) | `error: target_unavailable` (`unsupported_target`: `unsupported binary format`) |

### 1.3 Direct Static Inspection Ledger

Outside REA CLI PE/archive runs, static file reads and Node.js structural parsers directly verified:
- Full folder inventories across `Plugins\Fruity\Generators` (`51`), `Plugins\Fruity\Effects` (`90`), `Shared` (`24` DLLs), `Data\Patches\Plugin database`, `Data\System\Plugin databases\Plugin database (simple)`, `Data\Templates` (`42` `.flp` files across 7 template categories), `System\Config`, `System\Hardware specific` (`30` controller profiles), `System\Tools`, `Artwork\Themes` (`13` `.flstheme`), `Artwork\Skins\Default`, and `Shared\Artwork\Fonts`.
- Asset extension scan across the install (excluding `Packs` and `img_shot`): `9,067` `.fst`, `859` `.png`, `809` `.nfo`, `609` `.fsc`, `292` `.jpg`, `165` `.flp`, `148` `.tga`, `136` `.bmp`, `116` `.ilcontrol`, `68` `.svg`, `24` `.pyscript`, `13` `.flstheme`, `11` `.tpr`, `3` `.ilfont`, `2` `.ncp`.
- Exact text & JSON config reads: `DEDZII.flstheme`, `Default.tpr`, `Default (hint above menu).tpr`, `Single line centered.tpr`, `NamePresets_Channel.txt`, `NamePresets_MixerSlot.txt`, `Pads - FPC default.tkp`, `Bevelled.ilcontrol`, `FLEX\data.json` & `cache.json` & `styletags.txt` & `typetags.txt`, `Shared\Python\Lib\midi.py`, `Master\references.txt`, `Help\flstudio.css`, `Help\WhatsNew.htm` (`26.1.2` on `2026/07/17` through `26.1.7` on `2026/09/28`), and `Plugin.nfo` (`ps_vendorname=Image-Line`).
- Binary header & TLV parser checks: `FLhd`/`FLdt` container parsing across 11 `.fst` templates/presets + `4 steps.fsc` + `Sampler.flp` (`cleanEOF = true`, `remaining = 0`), `shape_*.raw` (`65,536 B`), `Env filter - default.fnv` (`104 B`), `ILGlyphsEx.ilfont` TrueType tables, and `Core Synths.flex2pack` header magic.

---

## 2. Built-in Plugins Inventory & SDK / ABI Boundaries

### 2.1 Complete Built-in Plugin Inventory (`OBSERVED`)

#### A. Host-Built-in Channel Types (No Dedicated Folder in `Plugins\Fruity\Generators`)
Verified present in `Data\Patches\Plugin database\Generators\`:
- `Audio Clip` (`Data\System\Default\Installed plugins\Generators\Fruity\Audio Clip.fst`, `713 B`, `CT_AudioClip = 4`)
- `Automation Clip` (`...\Automation Clip.fst`, `896 B`, `CT_AutoClip = 5`)
- `Layer` (`...\Layer.fst`, `775 B`, `CT_Layer = 3`)
- `Sampler` (`...\Sampler.fst`, `710 B`, `Data\System\SamplerTrack.fst`, `714 B`, `CT_Sampler = 0`)

#### B. Generators (`51` folders under `Plugins\Fruity\Generators\`)
Every generator folder contains at least one DLL (`0` DLL-less folders). Grouped by `Data\Patches\Plugin database\Generators\`:
- **Controller (2):** `Fruity Envelope Controller`, `Fruity Keyboard Controller`
- **Drum (9):** `BassDrum`*, `Drumaxx`*, `Drumpad`*, `FPC`, `Fruit Kick`, `Fruity DrumSynth Live`, `Fruity Slicer`, `Fruity Slicer 2`*, `Slicex` (+ `Ogun` cross-listed in Drum & Synth special)
- **MIDI (2):** `Dashboard`, `MIDI Out`
- **Misc (7 on disk):** `BooBass`, `FL Keys`, `FL Studio Mobile`, `FL Studio Mobile Rack`, `Fruity Voltage Controller`, `ReWired`, `Soundfont Player` (`SoundFont Player` in DB)
- **Patcher (1 here; VFX tools cross-listed):** `Patcher` (note: `VFX Color Mapper`, `VFX Envelope`, `VFX Key Mapper`, `VFX Keyboard Splitter`, `VFX Level Scaler`, `VFX Script`, `VFX Sequencer` reside physically in `Plugins\Fruity\Effects\` and appear under both `Generators\Patcher` and `Effects\Patcher`)
- **Sampler (3 on disk):** `DirectWave`, `Fruity Granulizer`, `Wave Traveller`
- **Synth classic (14):** `3x Osc`*, `FLEX`*, `Fruity DX10`, `GMS`, `Harmless`, `Kepler`*, `Kepler Exo`*, `Minisynth` (`MiniSynth` in DB), `PoiZone`*, `Sawer`*, `SimSynth`, `Sytrus`, `Toxic Biohazard`, `Transistor Bass`*
- **Synth special (7):** `Autogun`, `BeepMap`, `Harmor`, `Morphine`, `Ogun`, `Plucked!`, `Sakura`*
- **Visual (2):** `Fruity Dance`, `Fruity Video Player`
- **In `Generators\` on disk but omitted from default Plugin Database (4):** `FL Slayer`*, `Fruity Wrapper` (internal VST/CLAP/AU host bridge), `Wasp`, `Wasp XT`

*\*Asterisk marks the **13 generators** using a split UI-wrapper + separate `engine*.dll` binary architecture.*

#### C. Effects (`90` folders under `Plugins\Fruity\Effects\`)
Every effect folder contains at least one DLL (`0` DLL-less folders). Grouped by `Data\Patches\Plugin database\Effects\`:
- **Controller (5):** `Control Surface`, `Fruity Formula Controller`, `Fruity Peak Controller`, `Fruity X-Y Controller`, `Fruity X-Y-Z Controller`
- **Delay reverb (7):** `Fruity Convolver`, `Fruity Delay 2`, `Fruity Delay 3`*, `Fruity Delay Bank`, `Fruity Reeverb 2`, `Luxeverb` (`LuxeVerb` in DB), `Multiband Delay`*
- **Distortion (6):** `Distructor`, `Fruity Blood Overdrive`, `Fruity Fast Dist`, `Fruity Soft Clipper` (cross-listed in Dynamics), `Fruity Squeeze`, `Fruity WaveShaper`, `Hardcore`
- **Dynamics (7 unique):** `Emphasis`, `Emphasizer`, `Fruity Compressor`, `Fruity Limiter`, `Fruity Multiband Compressor`, `Maximus`, `Soundgoodizer`, `Transient Processor`*
- **Filter (6):** `EQUO`, `Frequency Splitter`*, `Fruity Filter`, `Fruity Love Philter`, `Fruity Parametric EQ`, `Fruity Parametric EQ 2`
- **Flanger / Modulation (7):** `Fruity Chorus`, `Fruity Flanger`, `Fruity Flangus`, `Fruity Phaser`, `Hyper Chorus`*, `Vintage Chorus`*, `Vintage Phaser`*
- **Gain / Stereo (6):** `Fruity Balance`, `Fruity PanOMatic`, `Fruity Send`, `Fruity Stereo Enhancer`, `Fruity Stereo Shaper`, `Spreader`
- **Misc (15):** `Edison`, `Effector`*, `FL Studio Mobile Rack FX`, `Frequency Shifter`*, `Fruity LSD`, `Fruity Scratcher`*, `Fruity Vocoder`, `Gross Beat`, `Low Lifter`, `Newtime`, `Newtone`*, `Pitch Shifter`, `Pitcher`, `Transmitter`, `Transporter`, `Vocodex`
- **Patcher & VFX (8):** `Patcher`, `VFX Color Mapper`, `VFX Envelope`, `VFX Key Mapper`, `VFX Keyboard Splitter`, `VFX Level Scaler`, `VFX Script`, `VFX Sequencer`*
- **Visual / Utility (9):** `Fruity Big Clock`, `Fruity dB Meter`, `Fruity HTML NoteBook`, `Fruity NoteBook`, `Fruity NoteBook 2`, `Fruity Spectroman`, `Razer Chroma`, `Tuner`*, `Wave Candy`, `ZGameEditor Visualizer`
- **In `Effects\` on disk but omitted from default Plugin Database (10 legacy/bridge):** `Fruity 7 Band EQ`, `Fruity Bass Boost`, `Fruity Center`, `Fruity Delay`, `Fruity Fast LP`, `Fruity Free Filter`, `Fruity Mute 2`, `Fruity Phase Inverter`, `Fruity Reeverb`, `Fruity Wrapper`

*\*Asterisk marks the **13 effects** using a split UI-wrapper + separate `engine*.dll` / `Newtone_Engine_x64.dll` binary architecture.*

*(Note: Total unique folder counts are exactly 51 Generators and 90 Effects; some DB categories cross-list e.g. `Ogun`, `Fruity Soft Clipper`, `Patcher`.)*

---

### 2.2 Four Observed Plugin / Engine ABI & SDK Boundary Patterns (`REA Evidence`)

| Pattern | Representative Plugins | Exported Entrypoints (`OBSERVED`) | Import Surface & UI Runtime (`OBSERVED`) | Architectural Boundary |
|---|---|---|---|---|
| **1. Monolithic Delphi VCL `FruityPlug`** | `Fruity Parametric EQ 2`, `Fruity Reeverb 2`, `Fruity Limiter`, `Fruity Delay`, `Fruity Delay 2`, `FPC`, `Sytrus`, `Edison`, `Maximus`, `SG_x64.dll` | PE `dll_name = FruityPlug_x64.dll`; 3 standard exports: `CreatePlugInstance`, `dbkFCallWrapperAddr`, `__dbk_fcall_wrapper` | 12–16 DLLs / 505–608 static imports (`user32`, `gdi32`, `comctl32`, `ole32`, `shell32`, `winmm`, `msacm32`, etc.) + 13–15 delay-import DLLs (`dwmapi.dll`, `uxtheme.dll`, `Shcore.dll`, `windowscodecs.dll`, `msimg32.dll`). RCDATA embeds Delphi DFM forms (`TFLBASEVECTORFORM`, `TSYNTHEDITORFORM`, `TSYNTHRESMODULE`, `TPALETTEEDITORFORM`, `TNAMEEDITFORM`, `TQUICKPOPUPMENUWINDOW`). | Single binary owns host SDK callback (`CreatePlugInstance`), VCL vector UI windowing, preset serialization, and DSP audio loop. |
| **2. Split Wrapper + Thin Pure-Compute `dispatch` Engine** | `3x Osc` (+ 12 other generators / 11 other FX with `engine_x64.dll`) | Wrapper (`3x Osc_x64.dll`): `FruityPlug_x64.dll` (`CreatePlugInstance`, Delphi wrappers) + `TINSEDITORFRAME` RCDATA.<br>Engine (`engine_x64.dll`, 221,696 B): **1 export** `dispatch@1` (`0x180001010`) | Engine imports **1 DLL** (`KERNEL32.dll`, 76 functions; `0` GUI/audio/GDI/OpenGL imports). | Clean headless DSP isolation: host/UI shim owns Delphi UI and channel settings (`TINSEDITORFRAME`); `engine_x64.dll` executes pure math/DSP via `dispatch`. |
| **3. Split Wrapper + VST2/OpenGL Engine & Dual-ABI Samplers** | `Fruity Delay 3`, `Fruity Slicer 2`, `DirectWave` | - `Delay 3\engine_x64.dll`: `?CreateEngine@@YAPEAUAEffect@@...`, `VSTPluginMain`, `MAIN`, `main`.<br>- `Slicer 2_x64.dll`: adds `DecodeAudioFile`, `FinishAudioFile`; `Slicer 2\engine_x64.dll`: `DispatchToEngine`, `CreatePlugInstance`.<br>- `DirectWave_x64.dll` (`DirectWave.dll`): `CreatePlugInstance`, `VSTPluginMain`. | Both `Delay 3\engine_x64.dll` (`224` imports) and `Slicer 2\engine_x64.dll` (`215` imports) statically import `OPENGL32.dll` (36 funcs), `d3d9.dll` (1), `dwmapi.dll`, `WINMM.dll`, `WindowsCodecs.dll`. `DirectWave_x64.dll` delegates sample playback to `Shared\DirectWaveCtEngine_x64.dll` (`CT_Process`, `CT_ProgramNames`). | Modern C++ DSP+GPU plugin pattern: GPU-accelerated (`OpenGL`/`D3D9`) waveform/analyzer UI + VST2/custom DSP engine hosted inside a standard `FruityPlug_x64.dll` Delphi shell. |
| **4. Split FLEX V2 Hybrid Online-Pack Engine** | `FLEX` (`FLEX_x64.dll`, `engine_x64.dll`, `engineV2_x64.dll`) | `FLEX_x64.dll`: `FruityPlug_x64.dll` (`CreatePlugInstance`).<br>`engineV2_x64.dll` (8,119,808 B): `FLEX2Dispatcher@1` (`0x1802ef020`), `CreatePlugInstance@2` (`0x1803085a0`). | `FLEX_x64.dll` imports `wininet.dll` (15 funcs for HTTP catalog/pack sync) alongside Win32/Delphi (`576` total static imports). `engineV2_x64.dll` imports `16` DLLs (`342` funcs) including `OPENGL32.dll` (36), `d3d9.dll`, `dwmapi.dll`, `WindowsCodecs.dll`, `dbghelp.dll` (6). | Clear split between store/HTTP pack manager (`FLEX_x64.dll`), legacy v1 engine (`engine_x64.dll`), and GPU-drawn v2 synth/rompler engine (`engineV2_x64.dll`). |

---

### 2.3 Shared DSP, Audio Utility & Vector Rendering DLLs (`Shared\*.dll`)

Directory inventory reveals **24 DLLs** in `Shared\`:
- **Audio DSP & Codec Engines:**
  - `ildsp_x64.dll` (`4,197,376 B`, `KERNEL32.dll`-only 73 imports, REA `ev_edaec0a7...` / `ev_0b4a0ccb...`) exports **10 reusable C++ DSP processor factories**:
    1. `GeneralPitchShifter_CreateInstance`
    2. `LimiterLite_CreateInstance`
    3. `Limiter_CreateInstance`
    4. `LowFreqEnhancer_CreateInstance`
    5. `PSOLA_CreateInstance`
    6. `Shimmer_CreateInstance`
    7. `StereoEnhancer_CreateInstance`
    8. `TransientLooper_CreateInstance`
    9. `Transmitter_CreateInstance`
    10. `WaveformColouring_CreateInstance`
  - `Reverb_x64.dll` (`492,544 B`, `KERNEL32.dll`-only 88 imports, REA `ev_1e2dc3c8...` / `ev_5362438c...`) exports `CreateReverbInstance`, `Process_Fruity_32FM_32FS`, and `Process_UF_32FM_32FS` (32-bit float mono-to-stereo & stereo-in/stereo-out reverb kernels).
  - `SG_x64.dll` (`5,892,096 B`, REA `ev_0745458e...`) uses the `FruityPlug_x64.dll` ABI (`CreatePlugInstance`) — Soundgoodizer engine shared across Maximus/Patcher/Soundgoodizer (`INFERRED` from `Maximus` preset folder `"Soundgoodizer presets"` and matching `FruityPlug` size/exports).
  - `dsp_ippv2_x64.dll` (`39,942,656 B`, 446 exports, REA `ev_7bba2f65...`) + `dsp_ippv2.dll`: Intel Integrated Performance Primitives (`ipp*`/`ippi*` SIMD FFT/image/signal primitives) plus `AggCreateInstance` (`0x1817c82f0`).
  - `DirectWaveCtEngine_x64.dll` (`4,788,736 B`, REA `ev_d613ee77...` / `ev_14302b8f...`) exports `CT_Process` and `CT_ProgramNames` (Chicken Systems Translator multi-format sample import library).
  - Uninspected by REA exports (directory `OBSERVED`): `elastique_x64.dll` (zplane élastique time-stretch/pitch), `beat_tracker.dll`, `REX Shared Library_x64.dll`, `EasyFLAC_x64.dll`, `LAMEenc_x64.dll`, `oggio_x64.dll`, `wavpackdll_x64.dll`, `DelZip64.dll`, `ILRemoteServer_x64.dll`, `ILTools_x64.dll`, `svctl64.dll`, `sveng64.dll`.
- **2D Vector & Font Rendering Engines (`OBSERVED`):**
  - `Blend2D.dll` (`2,065,920 B`, `KERNEL32.dll`-only 94 imports, REA `ev_7cbefb59...` / `ev_ecb3033b...`) exports **1 symbol**: `AggCreateInstance@1` (`0x180059a60`) — Image-Line wraps Blend2D behind the legacy Anti-Grain Geometry (`AggCreateInstance`) interface also present in `dsp_ippv2_x64.dll`.
  - `ILSvg_x64.dll` (`1,504,256 B`, `KERNEL32.dll`-only 83 imports, REA `ev_a594be20...` / `ev_8ed78b2f...`) exports `svgCreate`, `svgDestroy`, `svgRender`.
  - `freetype_x64.dll`, `freetype.dll`, `QuickFontCache_x64.dll`, `QuickFontCache.dll` (text rasterization & glyph atlas cache).

---

## 3. Core Generator & Effect DSP / Parameter Specifications

Because Ghidra/IDA disassembly was outside this toolset, proprietary Delphi/C++ internal parameter tables are explicitly marked where `INFERRED` or `UNKNOWN`. All host-level (`REC_*`, `.fst`, `.raw`, `.fnv`) parameters and DSP engine exports listed below are directly `OBSERVED`.

### 3.1 Host Built-ins: `Sampler`, `Audio Clip`, `Automation Clip`, `Layer`

- **OBSERVED (`.fst` templates + `Shared\Python\Lib\midi.py` + `Data\System\`):**
  - **Channel Types:** `CT_Sampler = 0`, `CT_Hybrid = 1`, `CT_GenPlug = 2`, `CT_Layer = 3`, `CT_AudioClip = 4`, `CT_AutoClip = 5`. Default channel volume `ChannelDefaultVolume = 1000 / 1280` (`0.78125`), default middle note `MiddleNote_Default = 60` (`C5` in FL numbering where `0 = C0` .. `131 = B10`).
  - **Host `REC_Chan_*` Parameter Slots (`midi.py`):** Volume (`+0`), Pan (`+1`), Filter Cutoff `FCut` (`+2`), Filter Resonance `FRes` (`+3`), Pitch (`+4`), Filter Type `FType` (`+5`), Portamento Time (`+6`), Mute (`+7`), Target Mixer Track `FXTrack` (`+8`), Gate Time (`+9`), Crossfade Loop (`+10`), Time Offset `TimeOfs` (`+11`), Swing Mix (`+12`), Sample Offset `SmpOfs` (`+13`), Stretch Time (`+14`), plus per-step/event offsets `OfsPan`..`OfsFRes` (`+16..+20`), legacy Channel Delay (`+0x200`, `+4 Time`), Arpeggiator (`+0x300`: `Chord +2`, `Time +3`, `Gate +4`, `Repeat +5`), Articulator Envelope & LFO (`+0x1000`: `Env_MA +8`, `Env_LFO_First +9`, `Env_LFOA +11`, `Env_Hole +13` — **5 identical 68-byte `id=218` envelope blocks** observed in `Sampler.fst`, `Audio Clip.fst`, `Automation Clip.fst`, `Layer.fst`, `SamplerTrack.fst`, and `Basic envelope.fst`), and Tracking (`+0x500`) / AutoClip (`+0x600`, `Automation Clip.fst` embeds a `181 B` `id=234` breakpoint curve).
  - **Resampling Interpolation Options (`SincIP_Realtime.txt` / `SincIP_Rendering.txt`, prior inspection):** Sinc resampling modes explicitly selectable separately for realtime playback vs offline export.
  - **Obsolete Channel FX Notice (`Legacy_ChanFX.txt`, prior inspection):** Legacy precomputed channel FX slots are deprecated in favor of Mixer inserts / Edison destructive edits.
- **INFERRED:**
  - `Sampler` runs a stereo/mono voice engine supporting root key `C5` pitch-shifting, time-stretching (via `elastique_x64.dll`), crossfade/loop points, SVF multi-mode filter (`FCut`/`FRes`/`FType`), 5 articulators (Volume, Pan, Mod X/Cutoff, Mod Y/Resonance, Pitch DAHDSR + LFO matching `id=218` x5), polyphony/cut-groups, and built-in channel arp/gate. `Audio Clip` shares the same host struct (`fmt=32`, 39 events, `713 B` vs `Sampler.fst` `710 B`) oriented for timeline disk/RAM clip triggering without envelope sustain gating by default (`id=145` = `0` vs Sampler `2`).

### 3.2 Core Generators

#### `3x Osc`
- **OBSERVED:** Wrapper `3x Osc_x64.dll` (`FruityPlug_x64.dll`, `TINSEDITORFRAME` RCDATA for integrated Channel Settings tabs) + pure-compute `engine_x64.dll` (`221,696 B`, single export `dispatch@1`, `KERNEL32.dll` only). Ships single preset `Default.fst` (`139 B`, `id=213` binary state = `44 B`). Host ships **6 single-cycle `65,536 B` float32 wavetables** (`16,384` samples each) in `Data\System\shape_*.raw` (`ana`, `noise`, `saw`, `sin`, `square`, `tri`).
- **INFERRED:** 3-oscillator subtractive tone generator selecting among sine, triangle, square, saw, rounded-saw/analog, noise, or custom user sample waveform (`shape_*.raw` parity), with coarse/fine detune, phase offset, stereo phase detune, mix levels (`Osc 2`, `Osc 3`, AM mod toggle), inheriting FL's wrapper filter/DAHDSR/LFO/arp (`TINSEDITORFRAME` + `REC_Chan_*`).
- **UNKNOWN:** Exact byte offset layout of the 44-byte `id=213` blob inside `3x Osc\Default.fst`.

#### `FLEX`
- **OBSERVED:** Dual-engine pack rompler/synth (`FLEX_x64.dll` with `wininet.dll` 15 HTTP APIs + `engineV2_x64.dll` with `FLEX2Dispatcher` & OpenGL/D3D9 + legacy `engine_x64.dll`).
  - `data.json` & `cache.json` catalog **64 official packs** (`Core Synths`, `Core 808s`, `Core Bass`, `Core Brass`, `Core Guitars`, `Core Pianos`, `Core Strings`, `Core Winds`, `General MIDI Library`, `Arksun Cityscape`, `Olbaid Compendium`, UVI packs, etc.).
  - **8 packs** pre-installed under `Data\Patches\Packs\FLEX\Packs\` (`6` legacy `.flexpack` + `2` v2 `.flex2pack`: `Core 808s.flex2pack`, `Core Synths.flex2pack`), each paired with an `18 B` `[Ini]\nVersion=5` `.ini`.
  - Tag taxonomy: `styletags.txt` (`12` tags: `Basic, Complex, Bright, Dark, Hard, Soft, Short, Long, Layer, Split, Evolving, Modulated`), `typetags.txt` (`17` tags: `Arpeggio, Bass, Bell, Brass, Guitar, Keys, Lead, Drone, Drum, Organ, Pad, Piano, Pluck, Sequence, String, SFX, Wind`).
  - Pack UI theming fields in `cache.json`/`data.json`: `color`, `knobColor`, `uiBackground`, `uiTile`.
  - Pack descriptions confirm **8 assignable macro faders** per preset and Engine V2 (`WhatsNew.htm` `26.1.x`).
- **INFERRED:** Macro-driven multi-engine preset synth (subtractive, wavetable, FM, multisample, physical-modeled) featuring browser tag filtering, 8 live macros, master filter/envelope/limiter/reverb/delay/chorus effects; in a clean BandLab-style rebuild, a lightweight multi-engine preset synth + tag browser cleanly replaces FLEX without `.flexpack` DRM dependency.
- **UNKNOWN:** Encrypted/proprietary binary internals of `.flexpack` and `.flex2pack` (REA explicitly rejected `Core Synths.flex2pack` as an unsupported binary format; direct inspection showed `01000002` + `presetsIndex`).

#### `FPC` (Fruity Pad Controller)
- **OBSERVED:** `FPC_x64.dll` (`6,067,200 B`, REA `ev_77a8f715...`), `145` PE resources including `55` RCDATA forms (`TMEAMPTOOLFORM`, `TMEARPTOOLFORM`, `TMEBLURTOOLFORM`, `TMECLAWTOOLFORM`, `TMEDECIMATETOOLFORM`, `TMEDENOISETOOLFORM`, `TMEDRUMSTRETCHTOOLFORM`, `TMEENVFILTERTOOLFORM`, `TMEEQTOOLFORM`, `TMELOOPTOOLFORM`, `TMEOGGOPTIONSFORM`, `TMEMP3OPTIONSFORM`, `TMEREVERBTOOLFORM`, `TMESCALETOOLFORM`, `TMESMOOTHTOOLFORM`, `TMESTRETCHTOOLFORM`, `TMEVOCALDENOISEFORM`, `TMEWAVPROPFORM`, `TMENVEDITOR`, `TDEVERBFORM`, `TSAVEKITDIALOG`, `TBRIDGEDEDITORFORM`). Ships 5 root preset folders/files (`Acoustic`, `Electronic`, `Multi audio output`, `Default.fst`, `Empty.fst`) and dedicated `Pads - FPC default.tkp` (`4x4 = 16` pads, `PadsDataNote0..15`, `PadsDataColor0..15`).
- **INFERRED:** 16-pad (A/B bank = 32 pads) velocity-layered drum machine with multi-output mixer routing (`Multi audio output`), cut/cut-by mute groups, pad envelope (`TMENVEDITOR`), built-in non-destructive sample editor tools (`TME*TOOLFORM` matching Edison's mini-editor tool suite), and built-in MIDI loop browser/export (`TSAVEKITDIALOG`).
- **UNKNOWN:** Exact binary kit `.fst` pad/layer struct without disassembly or full kit `.fst` decoding.

#### `DirectWave`, `Fruity Slicer 2`, `Sytrus`
- **OBSERVED:**
  - `DirectWave_x64.dll` (`1,120,256 B`) exports both `CreatePlugInstance` and `VSTPluginMain`, statically linking `MSACM32.dll` and pairing with `Shared\DirectWaveCtEngine_x64.dll` (`4,788,736 B`, `CT_Process`, `CT_ProgramNames`) for multi-zone multisampling and external format import.
  - `Fruity Slicer 2_x64.dll` (`5,930,496 B`) adds `DecodeAudioFile`/`FinishAudioFile` exports alongside Delphi `FruityPlug` exports, paired with an OpenGL/D3D9 `engine_x64.dll` (`2,738,176 B`, `DispatchToEngine`, `CreatePlugInstance`).
  - `Sytrus_x64.dll` (`6,269,440 B`, `FruityPlug_x64.dll`) ships **28 preset categories/files** (`Arp`, `Bass`, `Bell`, `Brass`, `Chromatics`, `Default subtractive.fst`, `Default.fst`, `Drum`, `DX7`, `Experimental`, `FX`, `Guitar`, etc.).
- **INFERRED:** Sytrus covers 6-operator FM/RM/subtractive matrix synthesis (`DX7` + `Default subtractive` presets); Slicer 2 adds GPU waveform slicing + time-stretch/pitch-shift playback mapped to consecutive Piano Roll notes; DirectWave provides keygroup/velocity-zone multisampling.

---

### 3.3 Core Effects & Mastering Pipeline

#### `Fruity Parametric EQ 2`
- **OBSERVED:** `Fruity Parametric EQ 2_x64.dll` (`4,036,608 B`, REA `ev_1fa59552...`, `FruityPlug_x64.dll`), `108` PE resources (`TFLBASEVECTORFORM`, `TSYNTHEDITORFORM`), `Default.fst` (`517 B`, `id=213` binary payload `= 354 B`), `Artwork\Spectrum.bmp` + `About.png`, `13` shipped presets (`20Hz + 18kHz cut`, `3 bands`, `30Hz + 18kHz cut`, `40Hz + 18kHz cut`, `40Hz cut`, `Default`, `Kick`, `Old Telephone`, `Peaking only`, `Quick Low Roll-Off`, `Radio`, `Tight Drum Sizzle`, plus 1). Theme keys `WaveClr0..5` + `WaveSpc0..5` define a 6-stop frequency color map. Compare host Mixer EQ constants (`REC_Mixer_EQ_First`, `8` bands x `{Gain, Freq, Q, Type}`).
- **INFERRED:** 7-band (plus high-resolution FFT spectrum / heat-strip analyzer from `Spectrum.bmp` + `WaveClr0..5`) IIR/linear-phase parametric equalizer supporting peaking, low/high shelf, low/high pass (`20Hz + 18kHz cut`, `Quick Low Roll-Off`), bandpass (`Radio`, `Old Telephone`), notch, and variable filter slope orders (`12/24/48 dB/oct` + steep cuts).
- **UNKNOWN:** Exact biquad topology (oversampling / zero-delay feedback / linear phase coefficient storage) inside the 354-byte `id=213` blob.

#### `Fruity Reeverb 2`
- **OBSERVED:** `Fruity Reeverb 2_x64.dll` (`3,831,808 B`, REA `ev_b6e16ce1...`, `FruityPlug_x64.dll`, `106` resources). `Default.fst` (`158 B`, `id=213` payload `= 53 B`). `6` presets: `Cathedral`, `Default`, `Drum Room`, `Large Hall`, `Small Studio`, `The Venue`. Meanwhile `Shared\Reverb_x64.dll` (`492,544 B`, `KERNEL32.dll`-only) exports `CreateReverbInstance`, `Process_Fruity_32FM_32FS`, `Process_UF_32FM_32FS` (not in `Reeverb2_x64.dll`'s static IAT, so either loaded dynamically or shared by FL Studio / other reverbs).
- **INFERRED:** Classic algorithmic stereo Schroeder/FDN reverb (`Small Studio`, `Drum Room`, `Large Hall`, `Cathedral`, `The Venue`) featuring pre-delay, room size, diffusion, decay time, high-cut/low-cut EQ, high-frequency damping, early reflection/wet/dry balance, stereo width, and Mid/Side processing (`Process_Fruity_32FM_32FS` = mono->stereo, `Process_UF_32FM_32FS` = stereo->stereo).
- **UNKNOWN:** Exact FDN delay-line tap lengths and mapping of the 53-byte `id=213` blob.

#### `Fruity Limiter`
- **OBSERVED:** `Fruity Limiter_x64.dll` (`3,868,160 B`, REA `ev_71f1990c...`, `FruityPlug_x64.dll`, `106` resources). `Default.fst` (`265 B`, `id=213` payload `= 161 B`). `13` presets whose exact names expose every major DSP mode:
  - *Limiter + Lookahead/Ceiling:* `Default`, `Max loudness`, `Max loudness (slight saturation)`, `Max loudness except noise`
  - *Compressor + Sidechain:* `Drum compression`, `Drum compression 2`, `Drum compression 3`, `Ducking music behind voice`
  - *Noise Gate / Expander:* `Noise gate`, `Drum expanding`
  - *Soft Saturation:* `For drums (slight saturation)`, `For drums`
  Compare `Shared\ildsp_x64.dll` exports `Limiter_CreateInstance` and `LimiterLite_CreateInstance`, plus `System\Config\Audio scripts\FX\Limiter.pyscript` (attack/release/ceiling/gain lookahead reference in Python).
- **INFERRED:** Dual-stage dynamics processor + real-time scrolling waveform/gain-reduction oscilloscope: **Compressor** (Threshold, Knee, Ratio, Attack, Release, Ahead, Sidechain channel select), **Brickwall Lookahead Limiter** (Ceiling, Gain, Attack/Ahead, Release curve 1..8, Sustain), **Soft Clipper / Saturator**, and **Noise Gate** (Gate Threshold, Gain, Release).

#### `Fruity Delay`, `Fruity Delay 2`, `Fruity Delay 3`
- **OBSERVED:**
  - `Fruity Delay_x64.dll` (`3,773,440 B`, omitted from Plugin DB — legacy).
  - `Fruity Delay 2_x64.dll` (`3,731,968 B`, standard monolithic `FruityPlug_x64.dll`, `505` static imports).
  - `Fruity Delay 3`: Wrapper `Fruity Delay 3_x64.dll` (`3,939,328 B`, `FruityPlug_x64.dll`) + C++ VST2/OpenGL engine `engine_x64.dll` (`1,195,008 B`, `?CreateEngine@@...`, `VSTPluginMain`, `OPENGL32.dll`, `d3d9.dll`). `Default.fst` (`242 B`, `id=213 = 108 B`). Ships **10 presets** revealing exact DSP capabilities: `Bandpass`, `Chorus`, `Default`, `Diffused`, `Mono`, `Ping pong`, `Resonator`, `Saturated`, `Stereoized`, `Tape`.
- **INFERRED:** `Fruity Delay 3` upgrades FL's basic tempo-synced stereo/ping-pong delay (`Delay 2`) into an analog/tape-capable creative delay featuring tempo-sync + millisecond modes, Keep Pitch / Tape time-modulation slew, LFO modulation (`Chorus`), resonant feedback LP/HP/BP filter (`Bandpass`, `Resonator`), soft-clip/wavefold feedback saturation (`Saturated`), diffuser (`Diffused`), stereo offset/width (`Mono`, `Stereoized`, `Ping pong`), and dry/wet level controls.

#### `Maximus`, `Edison`, `Fruity Wrapper`, & CloudBounce/TDR Auto-Mastering
- **OBSERVED:**
  - `Maximus_x64.dll` (`5,904,384 B`, `FruityPlug_x64.dll`): `7` preset dirs (`De-essing`, `Default.fst`, `Fancy`, `Insert`, `Mastering`, `Soundgoodizer presets`, `Vocals`) -> 3-band + master spline-curve compressor/limiter/expander/saturator + stereo separation.
  - `Edison_x64.dll` (`6,223,360 B`, `FruityPlug_x64.dll`): integrated audio recorder/editor, also exposing Python DSP scripting (`System\Config\Audio scripts\Reference.txt` + `Amp`, `FX`, `Generation`, `Regions` scripts including `Limiter.pyscript`, `Destructoid.pyscript`, `Ring modulation.pyscript`, `Pulse generator.pyscript`).
  - `Fruity Wrapper_x64.dll` (`5,998,080 B`, `FruityPlug_x64.dll`): VST/VST3/CLAP host bridge (confirmed via `REC_WrapperModWheel`, `REC_WrapperAfterTouch` in `midi.py` and dual presence in `Generators` + `Effects`).
  - **Auto-Mastering Engine (`System\Config\Master\references.txt`):** Plain JSON containing **32 genre/target profiles** (`CloudBounce Default`, `EXT_REF_DEFAULT`, genre targets) driving **4 Tokyo Dawn Labs mastering processors** via serialized parameter presets: `TDRSlickEQM` (mastering EQ), `TDRKotelnikovGE` (bus compressor), `TDRNovaGE` (dynamic EQ), `TDRLimiter6GE` (compressor/HF-limiter/clipper/true-peak limiter).

---

## 4. UI Architecture, Modules, Layouts, Assets & Scripting

### 4.1 Window Architecture & Floating Toolbar System (`OBSERVED`)

- **Core Window IDs (`Shared\Python\Lib\midi.py`):**
  `widMixer = 0`, `widChannelRack = 1`, `widPlaylist = 2`, `widPianoRoll = 3`, `widBrowser = 4`, `widPlugin = 5`, `widPluginEffect = 6`, `widPluginGenerator = 7`, `widPluginPicker = 8`.
- **Toolbar Presets (`System\Config\Toolbar presets\*.tpr`, `11` presets):**
  Compare `Default.tpr` / `Default (hint above menu).tpr` (2-row layout) against `Compact.tpr`, `Single line.tpr`, `Single line centered.tpr` (1-row compressed bars). Named modular toolbar panels/widgets observed:
  - **System & Menu:** `MenuPanel`, `SysBtnsPanel`, `SettingsPanel`, `UndoBtn`, `SaveAsBtn`, `RenderBtn`, `SongSetBtn`, `DownloaderBtn`, `HelpBtn`
  - **Transport & Clock:** `TimePanel`, `PositionToolbar`, `VolumePanel`, `PitchPanel`, `PatternPanel`, `SnapPanel`
  - **Modes & Recording Switches:** `MetronomeBtn`, `PrecountBtn`, `LoopRecordBtn`, `StartOnInputBtn`, `BlendRecordBtn`, `KbToMIDIBtn`, `AutoScrollBtn`, `StepEditBtn`, `EnableGroupsBtn`, `MultiLinkBtn`, `RecAudioBtn`, `EditAudioBtn`
  - **View Toggle & Telemetry:** `InfoBoxPanel` (Hint Bar), `MonitorPanel`, `CPUPanel`, `ChordDetectionPanel`, `ViewPLBtn..ViewKbBtn` (`View` toggles for Playlist/Piano Roll/Channel Rack/Mixer/Browser/Touch Keyboard), `ShopToolbar`, `OnlineToolBar`, `GopherBtn`, `ShiftKeyBtn`/`CtrlKeyBtn`/`AltKeyBtn` (touchscreen modifiers).

### 4.2 Core Workspace Modules (`OBSERVED` + `INFERRED`)

| FL Studio Module | Observed Data, Controls & Constants | Workflow Role |
|---|---|---|
| **Browser** | `System\Config\Browser\Snap1.scr`..`Snap3.scr` (`All`, `Current project`, `Plugin database`), `Infos\*.nfo` (`Backup`, `Recorded`, `Rendered`, `Project bones`, `Sliced audio`) storing `Tip=`, `SortBy=`, `ColIndex=`, `IconIndex=`. | Sample preview, plugin DB drag-and-drop, project bones (channel/score/automation extraction), versioned backups, recorded/sliced audio libraries. |
| **Channel Rack & Step Sequencer** | Channel types `CT_Sampler=0..CT_AutoClip=5`; `REC_Chan_Mute`, `Vol`, `Pan`, `FXTrack`; `DotVol_Default=100` (`DotVol_Max=128`), `DotPan_Default=64`; `StepEven`/`StepOdd` 4-step beat shading; `NamePresets_Channel.txt` (`30` auto-name/color/icon presets). | Pattern-scoped generator rack + 16/64-step sequencer with per-step Graph Editor offsets (`OfsPan`, `OfsVol`, `OfsPitch`, `OfsFCut`, `OfsFRes`) or instant switch to Piano Roll. |
| **Piano Roll** | Pitch `0=C0..131=B10` (`MiddleNote_Default=60=C5`); `NoteColor0..15` (`.flstheme` + `Default.ncp` / `High contrast.ncp`) for 16 MIDI/voice groups + slide/porta (`REC_Chan_NoteSlide*`); `Chords.map`; Python script tools (`Arpeggiator`, `Euclidean`, `Humanize`, `Note repeater sprinkler`, `Select by velocity and more`); `System\Tools\Chord progression` (`cpt.pyscript`). | Per-channel melodic & percussion editor with slide notes, portamento, 16-color MIDI/filter groups, ghost notes, chord stamps, and live Python DSP/MIDI generators. |
| **Playlist** | `EETool_*` (`0=Pencil`, `1=Brush`, `2=Del`, `3=IP/Interpolate`, `4=Sel`, `5=Zoom`, `6=Cut`, `7=Play`, `8=Slip`, `9=Mute`, `10=Step`); `Snap_*` (`-2=Default`, `0=Line`, `1=Cell`, `3=None`, `4..8=1/6..1 Step`, `9..14=1/6..1 Beat/Bar`, `16=Events`, `17=Markers`; flags `Snap_ForceCell=256`, `Snap_AltNone=512`); `REC_Pat_Clip`, `REC_PLTrack_First`; `Legacy_PatBlocks.txt` confirms legacy Pattern Blocks are deprecated in favor of free-form clips. | Non-linear arrangement timeline mixing Pattern Clips, Audio Clips, and Automation Clips on color-coded/locked instrument/audio/group tracks (`NamePresets_PlaylistTrack.txt`). |
| **Mixer** | **128 tracks** (`0..126` + `REC_GlobalPlugTrack = 127`), **64 FX slots/track** (`0x2000 >> 6`) each with `REC_Plug_Mute` & `REC_Plug_MixLevel`, **up to 512 sends** (`REC_Mixer_Send_First + 0..511`), track Vol (`TackDefaultVolume = 800/1000 = 0.8`), Pan, Stereo Separation (`REC_Mixer_SS`), and an **8-band built-in EQ** (`REC_Mixer_EQ_Gain/Freq/Q/Type` x8); `NamePresets_MixerSlot.txt` (`30` slot styles). Volume fader taper observed in `utils.py`: `VolTodB = round(log10((exp(v * ln(11)) - 1) * 0.1) * 20, 1)`. | Flexible bus-routing console with unlimited sidechain/send matrix, pre/post gain staging, built-in 8-band track EQ, wet/dry mix knob on every FX slot, and Track-linked workflow. |

### 4.3 Themes, Color Encoding, Fonts & Vector Widget System (`OBSERVED`)

- **Theme Format (`Artwork\Themes\*.flstheme`, `13` themes):** Plain INI key-value files. Complete token set observed verbatim in `DEDZII\DEDZII.flstheme` (`62` lines):
  - Global transforms & toggles: `Hue`, `Saturation`, `Lightness`, `Contrast`, `Lightmode`, `OverrideClips`
  - Core UI palette: `Text`, `TextColor`, `Selected`, `Highlight`, `Mute`, `Option`, `BackColor`
  - Step Sequencer & Grid backgrounds: `StepEven`, `StepOdd`, `PRGridback`/`PRGridCustom`/`PRGridContrast`, `PLGridback`/`PLGridCustom`/`PLGridContrast`, `EEGridback`/`EEGridCustom`/`EEGridContrast`
  - Meters & Spectral Gradients: `Meter0..5` (6 stops), `WaveClr0..5` + `WaveSpc0..5` (6 gradient stops + normalized positions `0.0..1.0`)
  - 16 MIDI/Note Colors: `NoteColor0..15`
  - Wallpaper/Splash: `BackMode`, `BackPicFilename`, `BackHTMLFileName`, `SplashAnim`
- **Color Encoding (`Shared\Python\Lib\utils.py` + `NamePresets_*.txt`):** 32-bit integers represent signed/unsigned Win32/Delphi `$AABBGGRR` or `$00BBGGRR` (`ColorToHex` unpacks 4 little-endian bytes `b, g, r, a` into `#rrggbb`). Negative values in `.flstheme` (e.g. `Meter0=-8810351`, `BackColor=-13172861`) are signed `int32` representations of 32-bit ARGB/BGRA (`0xAArrggbb` / `0xAAbbggrr` — exact channel order in Delphi `TAlphaColor` vs `TColor` confirmed as BGR in `utils.ColorToHex`).
- **Fonts & Glyph System (`Shared\Artwork\Fonts\` + `Help\flstudio.css`):**
  - UI & display fonts include `Barlow`, `Cuprum`, `OpenSans`, `OpenSans-Condensed`, `Orbitron`, `Oswald`, `PT Sans`, `Roboto Condensed`, `Ubuntu`, `WebSymbols`, plus 3 custom TrueType fonts (`.ilfont`, verified `00010000` SFNT/`OS/2`/`cmap` headers): `ILGlyphsEx.ilfont` (also present as `Help\fonts\ILGlyphsEx.svg`), `ILCursors.ilfont`, `ILLogos.ilfont`.
  - `Help\flstudio.css` exposes exact Private Use Area (`PUA`) glyph codepoints for `Conv_ILGlyphsEx` icons (`.i_foreground:before` `\f44c` through `.i_cloud:before` `\F51E`).
- **Vector Widget Grammar (`Control Surface\Artwork\Styles\`, `116` `.ilcontrol` files across 9 types):** Declarative Delphi object trees (`TVectorWheel` knobs, `TQuickBtn` buttons, `TVectorBevel` frames, plus `CheckBoxes`, `DigiWheels`, `Keyboards`, `Labels`, `Sliders`, `XYs`) with explicit vector geometry parameters (`RailStyle`, `CapStyle`, `PointerStyle`, `CapSize`, `DentCount`, `FillColor`, `RailColor`, `RulerSmallSteps`, `GearShadowSize`).
- **Legacy TGA vs Modern SVG Split:** `68` `.svg` assets power `ILGlyphsEx.svg`, `System\Languages\*.svg` (8 locale flags), `Fruity Scratcher`, `ZGameEditor Visualizer`, and Effects preset overlays via `ILSvg_x64.dll` + `Blend2D.dll`. Conversely, `148` legacy `.tga` textures remain confined to 7 older plugins (`Hardcore`, `Pitcher`, `Dashboard`, `GMS`, `Minisynth`, `Morphine`, `Toxic Biohazard`).

### 4.4 Input, Controller Hardware & Scripting APIs (`OBSERVED` + `UNKNOWN`)

- **Typing-to-Piano & Touch Input:** `31` `.scr` scale/layout files under `System\Config\Typing to piano\` (`Layout Piano`, `Layout FPC (C4)`, `Layout Slicex (C4)`, `Layout Janko`, `Layout Performance mode`, plus 26 scale chordmaps/scales) and `6` `.tkp` multi-touch presets (`Default`, `Keys`, `Keys - 2 rows`, `Pads - 4x4`, `Pads - 8x4`, `Pads - FPC default`).
- **Hardware Controller Layer:** `30` factory controller profiles under `System\Hardware specific\` (`Akai FL Studio Fire`, `Novation Launchpad/Launchkey`, `Korg nanoKONTROL/NanoPAD`, `NI MASCHINE`, etc.) + embedded `Shared\Python\python312.zip` (`600` modules, REA `ev_7ba6a4f9...`) powering MIDI controller scripts, `flpianoroll`, Edison Audio Scripts, and FL Studio Remote Scripts (`flrInit`, `rerollLS*`).
- **Shortcuts (`UNKNOWN` full desktop table):** `Plugins\Fruity\Generators\FL Studio Mobile\Installed\Keyboard Shortcuts\windows.json` documents the **mobile rack sub-plugin** shortcuts (`43` lines), whereas FL Studio's desktop global shortcut table (`F5` Playlist, `F6` Channel Rack, `F7` Piano Roll, `F9` Mixer, etc.) is compiled inside the desktop binary (`UNKNOWN` statically from config files alone).

---

## 5. Project, Score, Preset & Archive Binary Formats

Direct binary parsing verified **exact clean EOF (`remaining = 0`)** across 12 `.flp`, `.fst`, and `.fsc` files sharing FL Studio's unified `FLhd` + `FLdt` TLV format (`OBSERVED`):

```text
+-----------------------------------------------------------------------+
| Header Chunk: "FLhd" (4B) | hdrLen=6 (u32 LE) | fmt (i16) | ch (u16) | ppq (u16) |
+-----------------------------------------------------------------------+
| Data Chunk:   "FLdt" (4B) | dtLen (u32 LE)    | Event Stream...       |
+-----------------------------------------------------------------------+
```

| Observed Variant | Header `fmt` | `ppq` | Sample Files Verified (`cleanEOF = true`) |
|---|---|---|---|
| **Project (`.flp`)** | `0x0000` (`0`) | `96` | `Sampler.flp` (`Data\Templates\*` templates, `42` `.flp` files across 7 folders) |
| **Piano Roll Score (`.fsc`)** | `0x0010` (`16`) | `96` | `4 steps.fsc` (`115 B`, `id=224` = `80 B` = `4 x 20B` notes) |
| **Channel / Sampler State (`.fst`)** | `0x0020` (`32`) | `96` | `Sampler.fst` (`710 B`), `Audio Clip.fst` (`713 B`), `Automation Clip.fst` (`896 B`), `Layer.fst` (`775 B`), `Basic envelope.fst` (`687 B`) |
| **Plugin Preset State (`.fst`)** | `0x0030` (`48`) | `96` | `3x Osc\Default.fst` (`139 B`), `PEQ2\Default.fst` (`517 B`), `Reeverb 2\Default.fst` (`158 B`), `Limiter\Default.fst` (`265 B`), `Delay 3\Default.fst` (`242 B`) |

- **TLV Event Tag Size Classes (`OBSERVED`):**
  - `id 0..63`: `1`-byte `u8` payload (`id=0` channel enabled, `id=20` loop, `id=21` channel type, `id=22` poly/cut, `id=28` plugin flags)
  - `id 64..127`: `2`-byte `u16 LE` payload (`id=64` channel idx, `id=69` pan, `id=70..76` mixer/fx/cutoff/res, `id=85..89` key/track)
  - `id 128..191`: `4`-byte `u32 LE` payload (`id=128` `$BBGGRR` color, `id=131..145` flags/stretch/type, `id=155` mixer/group idx, `id=159` FL build number `4033`)
  - `id 192..255`: ULEB128 varint length + byte payload (`id=192` ASCII channel name, `id=199` version C-string e.g. `"21.2.99.4033\0"`, `id=201` ASCII/UTF-16LE plugin name, `id=209` envelope/filter flags, `id=212` `52 B` FruityPlug window/host header, `id=213` raw plugin parameter state blob, `id=215` `92..116 B` sample/poly params, `id=218` `68 B` articulator envelope x5, `id=224` Piano Roll note array, `id=234` `181 B` Automation Clip spline).
- **Piano Roll Note Array (`id=224`) Record Formats (`OBSERVED`):**
  - **`20`-byte record (`4 steps.fsc`, `fmt=0x0010`):** `u32 time` | `u16 flags (0x4000)` | `u16 chan` | `u32 dur (96)` | `u32 note (48=C4)` | `u8 pan (64)` | `u8 vel (100)` | `u8 modX (128)` | `u8 modY (80)`.
  - **`24`-byte record (`Sampler.flp`, `fmt=0x0000`):** identical `20 B` base + `u16 group + u8 fine_pitch + u8 release`.
- **Supporting Binary Formats (`OBSERVED`):**
  - `Data\System\shape_*.raw`: raw `float32` single-cycle waves (`65,536 B = 16,384` samples).
  - `.fnv` (e.g., `Env filter - default.fnv`, `104 B`): proprietary envelope curve header + `float64` (`0.5` / `1.0`) breakpoint values.
  - `.nfo`: INI sidecar metadata for Browser folders/plugins (`Tip`, `SortBy`, `ColIndex`, `IconIndex`, `Bitmap`, `ps_vendorname`).
  - `.flex2pack`: custom pack container starting with binary tag `01000002` + `presetsIndex` (not ZIP/TAR/PE; rejected by REA).
  - `Shared\Python\python312.zip`: standard ZIP (`3,814,526 B`, `600` files, REA `ev_7ba6a4f9...`).

---

## 6. Clean BandLab-Style Dark Studio UI Rebuild Blueprint

### 6.1 Diagnosing FL Studio's UX Friction vs Power Strengths

| FL Studio Component | Core Production Strength (Keep) | UX Clutter / Friction (Replace) |
|---|---|---|
| **Window Model** | Instant switching between Playlist, Step Sequencer, Piano Roll, Mixer, Browser. | 9+ independent overlapping floating windows (`wid0..wid8`) plus dozens of floating plugin popups covering arrangement/controls. |
| **Toolbar & Hint Bar** | Compact global transport, Pattern selector, Snap, Recording switches, CPU/peak meter, live Hint hover descriptions. | Dense 2-row 40+ button icon bar (`.tpr`) with shop/news/cloud clutter (`ShopToolbar`, `OnlineToolBar`) and tiny detached controls. |
| **Channel Rack + Playlist** | Unmatched speed for pattern-based drum/synth beatmaking + free-form arrangement clips. | Forced separation between Channel Rack channels, Playlist rows, and Mixer tracks (channels start unrouted unless manually linked or using Track Mode). |
| **Plugin GUIs** | High-contrast vector meters/curves (PEQ2 spectrum, Limiter GR history, `TVectorWheel` knobs) & per-slot wet/dry mix. | Inconsistent mix of legacy `.tga` bitmap plugins, nested modal tool dialogs, and floating windows stacking over the Mixer. |

### 6.2 Proposed 4-Zone Clutter-Free Studio Architecture (Pure-Rust `egui`/`eframe`)

Preserve 100% of FL Studio's pattern/clip/mixer power inside a **single unified window** with zero floating-window chaos:

```text
+---------------------------------------------------------------------------------------------------+
| ZONE 1: UNIFIED TOP TRANSPORT & STATUS HEADER (46px, single row — replaces multi-row .tpr clutter)|
| [Project Menu] [Undo/Redo] | [Pat ▼ +New] [PAT/SONG] [▶ ⏹ ●] [Met/Pre/Loop] | [140.0 BPM] [001:01] |
| | [Snap ▼] [Tool: Draw/Paint/Cut/Sel] | [Hint Status Pill] | [Master Vol] [Peak/CPU] [Layout]   |
+-------------------+-------------------------------------------------------------------------------+
| ZONE 2: LEFT      | ZONE 3: PRIMARY CENTER CANVAS — PLAYLIST / ARRANGEMENT TIMELINE             |
| COLLAPSIBLE       | - Unified Track Headers (Track Color $BBGGRR->RGBA, Name, Mute/Solo, Arm,     |
| DRAWER (260px)    |   Meter, Auto-linked Mixer Bus Pill, Track Gain/Pan)                          |
|                   | - Single Horizontal Grid: Pattern Clips + Audio Clips + Inline Automation      |
| Tabs:             | - Snap modes (`Snap_Line..Bar/Step`, `EETool_*` hover cursor tools)           |
| [Files/Samples]   | - Direct clip drag-resize, slip-edit, fade handles, Slice (`Cut`) & Paint      |
| [Instruments]     +-------------------------------------------------------------------------------+
| [Audio FX]        | ZONE 4: DOCKED / TABBED BOTTOM STUDIO WORKSPACE (Resizable, F6/F7/F9/F10)     |
| [Presets/.fst]    | Tabs: [Step Sequencer]  [Piano Roll]  [Mixer Console]  [Instrument & FX Rack] |
|                   | ----------------------------------------------------------------------------- |
| Instant drag to   | Active Tab Renders Full-Width Inside Clean Docked Pane (Optional Tear-Out)    |
| Track or Rack!    | (e.g., BandLab-style horizontal Chain of Synth -> PEQ -> Delay -> Limiter)     |
+-------------------+-------------------------------------------------------------------------------+
```

### 6.3 Exact Module-by-Module Functional Mapping

1. **Zone 1 — Unified Transport & Context Header (Single 46px Row):**
   - Consolidates `MenuPanel`, `UndoBtn`, `PatternPanel` (`+` new pattern, quick clone, pattern color), `PAT`/`SONG` mode toggle, `Transport` (`Play`/`Stop`/`Record`), `Metronome`/`Precount`/`LoopRecord`, `BPM` drag-pill + `TimePanel` (`Bar:Beat:Step`), `SnapPanel` (mapping FL's `Snap_Step`, `Snap_HalfStep`, `Snap_Beat`, `Snap_Bar`, `Snap_None`), `EETool_*` compact 5-tool pill (`Draw`, `Paint`, `Erase`, `Slice`, `Select`), `InfoBoxPanel` unobtrusive hover-hint status readout, and `Master` gain + peak/CPU bar. Drops `ShopToolbar`, `OnlineToolBar`, and redundant shortcut matrices.
2. **Zone 2 — Collapsible Asset & Plugin Drawer (260px, `[B]` toggle):**
   - Replaces both FL's `Browser` (`Snap1..3`) and full-screen `widPluginPicker=8` with a fast search-filtered drawer: **Sounds/Samples** (click-to-audition), **Instruments** (`3x Osc Subtractive`, `Sampler`, `16-Pad Drum Rack`, `FM Synth`), **Audio FX** (`Parametric EQ`, `Compressor/Limiter`, `Stereo/Tape Delay`, `Algorithmic Reverb`, `Soft Clipper/Saturator`), and **Presets**. Dragging an instrument onto empty Playlist space creates a Track + linked Mixer bus automatically (making FL's "Instrument Track" workflow the effortless default).
3. **Zone 3 — Playlist Timeline (Always-On Center Workspace):**
   - Retains FL Studio's signature superpower: reusable **Pattern Clips** (any pattern can be placed on any lane and repeated/sliced/unique-cloned) alongside **Audio Clips** and **Automation Lanes**, while eliminating legacy `PatBlocks`.
   - Uses `Snap_*` quantization (`96 PPQ` base resolution from `.flp`/`.fsc`, or higher internal sub-tick precision) and `EETool_*` editing actions (`Draw`/`Brush` repetition, `Cut` razor, `Slip` audio offset, `Mute` clip, `Interpolate` automation).
4. **Zone 4 — Unified Tabbed Bottom Studio Workspace (Zero Overlapping Windows):**
   - **Tab 1 — Step Sequencer / Channel Rack:** Shows channels scoped to the active Pattern (`StepEven`/`StepOdd` 4-step beat grouping, `16`/`32`/`64` steps, swing slider mirroring `REC_MainShuffle`), per-channel volume (`ChannelDefaultVolume = 0.78125`), pan, mute/solo, mixer route badge, and collapsible per-step Velocity/Pitch/Mod graph editor (`DotVol_Default=100`, `DotPan_Default=64`).
   - **Tab 2 — Piano Roll:** Embedded full-width editor for the selected Pattern+Channel. Implements `C0..B10` (`MiddleNote=60/C5`), `NoteColor0..15` voice/slide groups, ghost notes of sibling channels in the pattern, bottom multi-parameter lane (`Velocity`, `Pan`, `Fine Pitch`, `Mod X`, `Mod Y`, `Note Release`), and one-click tool popover built directly from FL's `Chords.map` stamps + `Euclidean` / `Arpeggiator` / `Humanize` / `Quantize` generators.
   - **Tab 3 — Mixer Console:** Compact docked console strip bank (track faders scaled via FL's exact `VolTodB` exponential taper, pan + stereo separation `REC_Mixer_SS`, 6-stop dB meter gradient, 3/8-band mini-EQ curve matching `REC_Mixer_EQ_*`, send knobs, and stacked per-slot FX pills with inline mute + `MixLevel` slider). Eliminates clicking small floating slot windows just to bypass or blend an FX unit.
   - **Tab 4 — Instrument & FX Chain Rack (BandLab Signature View):** Horizontal signal-flow rack (`left -> right`) for the currently selected Channel/Track:
     - **Card 1 (Source Generator):** Clean dark vector card for `3x Osc` (3 waveforms from `shape_*.raw`, detune, mix, SVF filter, DAHDSR), `Sampler` (waveform preview, start/length/fade, pitch, filter, DAHDSR), or `16-Pad Drum Kit` (`FPC` 4x4 grid + per-pad tune/decay/pan/level).
     - **Cards 2..N (FX Chain Inserts):** Inline reorderable cards with bypass toggle, preset selector, and Mix% dial (`PEQ` with live 7-band curve + FFT backdrop; `Limiter/Comp` with scrolling gain-reduction trace; `Delay` with tempo sync + ping-pong/filter/tape drive; `Reverb` with room/decay/pre-delay/damp/width). Knobs follow `TVectorWheel` (`Bevelled.ilcontrol`) vector aesthetics: smooth arc rail gauge + crisp bevel cap + pointer line + mouse-drag micro-precision (`Ctrl`/right-click reset).

### 6.4 Clean Dark Studio Color & Typography Token Spec (Rust `egui` Target)

Derived from FL Studio's dark CSS (`.insideFl` `#172025`, `#1f282d`, `#283136`), `Dark.flstheme` / `DEDZII.flstheme` structure, and BandLab-style dark contrast ergonomics:

| UI Token Role | Hex Value | Purpose in Clean Studio Rebuild |
|---|---|---|
| `bg_canvas` | `#12161A` | Main Playlist timeline background & empty rack canvas (`PRGridback`/`PLGridback` dark base) |
| `bg_panel` | `#181D23` | Top transport bar, left Browser drawer, bottom Studio tab bar |
| `bg_surface` | `#202730` | Elevated channel strips, FX rack module cards, mixer strips, `StepEven` buttons |
| `bg_surface_alt` | `#27303B` | Hover surfaces, alternating `StepOdd` 4-step beat groups, Piano Roll black-key rows |
| `border_subtle` | `#2F3A47` | Hairline 1px panel dividers, rack card borders, timeline bar/beat grid lines |
| `text_primary` | `#E6ECF2` | Transport readouts, active channel labels, parameter values |
| `text_muted` | `#8B99A8` | Secondary labels, inactive tabs, dB scale ticks, hint bar text |
| `accent_primary` | `#FF6E30` | Record arm, active clip focus, FL-inspired warm amber highlight (`Highlight` token) |
| `accent_secondary` | `#22D3A6` | Play active state, Step Sequencer active beat, EQ/envelope vector curves |
| `meter_low` / `mid` / `clip` | `#22D3A6` / `#F59E0B` / `#EF4444` | 6-stop dB meter gradient (`Meter0..5` clean semantic rebuild) |
| `channel_palette_8` | `#E06C75`, `#E5A93C`, `#98C379`, `#56B6C2`, `#61AFEF`, `#A78BFA`, `#F472B6`, `#94A3B8` | Automatic `$BBGGRR -> RGBA` track/pattern/note group palette (`NamePresets_Channel` + `NoteColor0..15` modernized) |

**Recommended Typography Stack (Pure-Rust embedded):** Clean sans-serif (`Inter` / `Barlow`-equivalent geometric sans) for track headers and module titles + tabular monospace (`JetBrains Mono` / `Roboto Mono`-style) for `BPM`, `Bar:Beat:Step`, `dB`, and `Hz` parameter readouts so values never jitter horizontally during knob drags or playback.

---

## 7. Open Unknowns Requiring Decompilation (Hand-Off Boundaries)

1. Exact internal `VTable` method offsets and binary parameter serialization layouts inside Delphi `CreatePlugInstance` (`id=213` chunks for `3x Osc`, `PEQ2`, `Reeverb 2`, `Limiter`, `Delay 3`, `Maximus`) cannot be determined statically without Ghidra/IDA disassembly.
2. Proprietary encrypted/binary pack layouts in `.flexpack` / `.flex2pack` (`Core Synths.flex2pack`) are unsupported by REA `inspect-artifact` and left opaque.
3. Complete global desktop keyboard shortcut table (`F1..F12`, modifiers) resides inside compiled host binary tables rather than external `.json`/`.ini` config files.
4. Runtime dynamic loading relationships (e.g., whether `Fruity Reeverb 2_x64.dll` dynamically `LoadLibrary`s `Shared\Reverb_x64.dll` or embeds its own copy) remain `INFERRED`/`UNKNOWN` statically.
