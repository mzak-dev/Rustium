# Changelog

All notable changes to Rustium. The release workflow writes this file from
[Conventional Commits](https://www.conventionalcommits.org/) (see `scripts/release.py`); versions follow
[Semantic Versioning](https://semver.org/), with breaking changes bumping the minor version while it is 0.x.

## [0.3.0](https://github.com/mzak-dev/Rustium/compare/v0.2.0...v0.3.0) - 2026-12-03

### Features

- **app:** rework the UI layout, add World mode and a per-axis brush ([a37f095](https://github.com/mzak-dev/Rustium/commit/a37f09540d8f40e63460c04aa9c028c23684d12c))

### Bug fixes

- **render:** load Open Image Denoise only from full paths on Windows ([2bb0274](https://github.com/mzak-dev/Rustium/commit/2bb02748ab376c63172da3581167cb0b375bb3b6))

## [0.2.0](https://github.com/mzak-dev/Rustium/releases/tag/v0.2.0) - 2026-11-12

### Features

- **core:** scene graph, picking and Brush, Fill, Mirror, Selection Commands ([6a0d91c](https://github.com/mzak-dev/Rustium/commit/6a0d91cfd1ffd2afc4926bbe354dea614e8d224c))
- **render:** draw Models as instances with a Transform and Focus dim ([f5caa82](https://github.com/mzak-dev/Rustium/commit/f5caa8270227b8b9353d078aa896eb80782b6025))
- **app:** Focus, tool gestures, tool wheel and Scene tree ([02cc41f](https://github.com/mzak-dev/Rustium/commit/02cc41fdc9591fb10ddf84c4d09b091fb3d06931))
- **core:** material graphs assigned to palette colors ([78d590f](https://github.com/mzak-dev/Rustium/commit/78d590ff9efe888de4bb3b49bbdb48c4a3012922))
- **render:** path tracer over the whole Scene ([a2b8a41](https://github.com/mzak-dev/Rustium/commit/a2b8a41d8c90c9566df8ebeef5931daf17fa927a))
- **app:** render mode HUD and temporary materials preview ([e5bc44a](https://github.com/mzak-dev/Rustium/commit/e5bc44a9e9e7a3025df98effb5f08575bdc05290))
- **mcp:** add in-process MCP server and Luau scripting ([bf01e30](https://github.com/mzak-dev/Rustium/commit/bf01e30e5d3515f011b215c99010b249c82b8630))
- **render:** add render styles, denoiser and depth of field to the path tracer ([c267211](https://github.com/mzak-dev/Rustium/commit/c267211e5cf4fdc02a59ff004b769aeee9122032))
- **render:** add an offline renderer and AOV passes ([30b26a8](https://github.com/mzak-dev/Rustium/commit/30b26a8800b8b3203fbc079797f7b81bbdb552ae))
- **app:** render turntable videos and the shot queue on a worker thread ([b3f74bd](https://github.com/mzak-dev/Rustium/commit/b3f74bd737b8a1e18c5b6051593eeb3409057316))
- **app:** style tiles, denoise, lens and output controls in the Render inspector ([456842d](https://github.com/mzak-dev/Rustium/commit/456842dde4e4085cf592845b89fc346cfae45d02))
- **core:** add .ruv scene files, MagicaVoxel .vox and JASC .pal formats ([c1f7251](https://github.com/mzak-dev/Rustium/commit/c1f7251c4f8acba2b3e80d9f926a3204aa9aafa7))
- **app:** add Open, Save, import/export, autosave recovery and recent files ([e8d7685](https://github.com/mzak-dev/Rustium/commit/e8d7685ddd1012bf9999ec4ad8e23eadf950c685))
- **core:** material node graphs with node library, edits and sample materials ([1ebbb4c](https://github.com/mzak-dev/Rustium/commit/1ebbb4c70c57f546bb283dbbab6dd93ad489ff6c))
- **render:** compile material graphs to WGSL and rebuild pipelines in the background ([b8cf4f0](https://github.com/mzak-dev/Rustium/commit/b8cf4f05db454e423b92f5f20b32e7ef7ef3023c))
- **core:** store node-graph materials in .ruv version 2 and validate them on load ([27e1379](https://github.com/mzak-dev/Rustium/commit/27e13790876cfd63cbdd3b7b757e1e843de8fb2e))
- **platform:** answer WM_NCHITTEST so Windows 11 shows Snap Layouts ([3bd07f1](https://github.com/mzak-dev/Rustium/commit/3bd07f1d7478d073cec1022abfce61ca79aa43e2))
- **app:** rebindable keyboard shortcuts with keymap import and export ([85d02c6](https://github.com/mzak-dev/Rustium/commit/85d02c665df3a889baaf8fda194f78c7c8dc3b01))
- **render:** hardware ray-query backend for the path tracer ([b06c78c](https://github.com/mzak-dev/Rustium/commit/b06c78ceab1781beaf752e0006dc229a83574f5c))
- **app:** choose the ray tracing engine in Settings and show the active one ([bf3489d](https://github.com/mzak-dev/Rustium/commit/bf3489d91251284aeb7253f7b52242c187c9ab5b))
- **render:** glass, haze and casts-shadow in the path tracer ([7c30edb](https://github.com/mzak-dev/Rustium/commit/7c30edbd72f133ee73ec1f745f8edcffea2c8fbc))
- **render:** dithered glass and haze in the raster viewport with a temporal resolve pass ([3d7fc00](https://github.com/mzak-dev/Rustium/commit/3d7fc005c62993a348d23a659637c217e449fbb6))
- **render:** settle temporal anti-aliasing while the view is still ([9fb983f](https://github.com/mzak-dev/Rustium/commit/9fb983f6438610f845a02fb5b83505c6c763b321))
- **app:** Effects mode with the Material node editor ([011b46a](https://github.com/mzak-dev/Rustium/commit/011b46aabf0aa5427b271bb05be558b8b8c0765a))
- **app:** custom context-aware viewport cursors and RMB tool wheel in every mode ([2751ac9](https://github.com/mzak-dev/Rustium/commit/2751ac9984fc12d0a3bc1b6bbe5e2e1749550fe7))
- **app:** run the editor in the browser on WebGPU ([7ac503d](https://github.com/mzak-dev/Rustium/commit/7ac503d18533e212c5d8e5145065c0f5bcd1ad97))
- **render:** draw instanced overlay cubes beside the chunk meshes ([14f428f](https://github.com/mzak-dev/Rustium/commit/14f428f03959face75378f1d0cdf3f1d7e72cc4a))
- **app:** animate voxel edits and preview the cells a Tool will change ([2a1e3e6](https://github.com/mzak-dev/Rustium/commit/2a1e3e687c9867d7506f0678c9d78986880aff32))
- **app:** show only the start screen while the editor loads, with its real progress ([0f5e474](https://github.com/mzak-dev/Rustium/commit/0f5e474f6f6d17756dee4f952717d728a621be3b))
- **mcp:** list, create and edit materials and assign them to palette colors ([45263be](https://github.com/mzak-dev/Rustium/commit/45263be666e11c5fc3cafa110083a780676a2a97))

### Bug fixes

- **mcp:** refuse requests that carry an Origin header ([f843244](https://github.com/mzak-dev/Rustium/commit/f8432445fe35c2984f6b3744ed4151d60d54b072))
- **app:** build the window attributes without a cfg-only mut ([c1e8a11](https://github.com/mzak-dev/Rustium/commit/c1e8a119a4c28a989e6d5bff23de0b599589c005))
- **core:** decode .vox rotations untransposed, export hidden Models, bound .ruv coordinates ([1a84b5b](https://github.com/mzak-dev/Rustium/commit/1a84b5b950a95ed659b0949f6eb887357641b0ab))
- **app:** keep the document clean on empty undo/redo and roll back a failed node duplicate ([6664b6f](https://github.com/mzak-dev/Rustium/commit/6664b6f90c2f5f1702e784b222ddc30256a321b6))
- **mcp:** reject unknown tool arguments so a stale material key cannot erase voxels ([bd5a2a0](https://github.com/mzak-dev/Rustium/commit/bd5a2a0ce524fde224cec353f4ead50bb634a79c))
- **app:** tie file outcomes to their document, keep recovery files safe and fsync saves ([a95a761](https://github.com/mzak-dev/Rustium/commit/a95a761a2256addd1005a6f0a034bb26ef9aada9))
- **render:** read large renders back in bands, log GPU errors and report a dead render thread ([6d8f48f](https://github.com/mzak-dev/Rustium/commit/6d8f48fd1d069d687b701800f4ad93675b552dc7))
- **app:** upload the Cube and Ball preview once instead of every frame ([5d82e4d](https://github.com/mzak-dev/Rustium/commit/5d82e4de4c7e1e2c12a6b83a0d036645245fd6e3))
- **render:** swap the color table together with the material shader and skip rebuilding a failed one ([c32c2c6](https://github.com/mzak-dev/Rustium/commit/c32c2c6d45261638a1ccd9169e6a727e76032525))
- **app:** keep the Windows maximize button clickable and highlighted over the caption hit-test ([d212e86](https://github.com/mzak-dev/Rustium/commit/d212e864599be27437d716ab200c27dd3aedd26d))
- **app:** let popups, menus and text fields own the Escape key ([6608067](https://github.com/mzak-dev/Rustium/commit/66080673bf225ef01857e723114fe1fb4dbf1189))
- **app:** create the log directory before the appender prunes it ([8403662](https://github.com/mzak-dev/Rustium/commit/840366239751325a95d9240c0bc38500a0410775))
- **app:** describe recent files by their first Nodes and fix the recovery wording ([29b12ac](https://github.com/mzak-dev/Rustium/commit/29b12acb3404859f2b3aa54ef94da0f35b855223))
- **app:** rework Settings layout and the start screen against the mockups ([b9913e1](https://github.com/mzak-dev/Rustium/commit/b9913e1dd980321c2e6f9474180b4a691b2379b7))
- **app:** add toolbar tooltips and keep centre islands clear of the corners ([dd86c60](https://github.com/mzak-dev/Rustium/commit/dd86c6077bd6534f141299b0fae9b23d380e2fa3))
- **render:** trace the ground under glass, keep the picture outside the region, time-budget the preview ([1ac6d68](https://github.com/mzak-dev/Rustium/commit/1ac6d68446951570871609fb0de6abe4dc85727a))
- **render:** lift the tonemap toe so dark Colors read like in Model mode ([87afaf2](https://github.com/mzak-dev/Rustium/commit/87afaf23908532eb3b06f64b6b9e2cc12986a21c))
- **app:** trace the preview at screen size, render saved images offline, keep Shots as saved views, orbit without jumping ([dbcd957](https://github.com/mzak-dev/Rustium/commit/dbcd95796deb1facf211fc11792ab25beebafc04))
- **app:** make the Render inspector match the mockup and correct the Polish strings ([a11abb9](https://github.com/mzak-dev/Rustium/commit/a11abb95067fc72ad789ff37d2a5d88e1b24c0bb))
- **app:** make Material name and node title typeable, drop dead Shading field, 16-column assign grid ([a600cde](https://github.com/mzak-dev/Rustium/commit/a600cde8c4cbb8ccf50b33bc0f930d6196d15a87))
- **core:** keep opaque faces next to transparent voxels in the mesher ([cc798a7](https://github.com/mzak-dev/Rustium/commit/cc798a77f255463299390958e5d0c8ee96b48cf9))
- **render:** honour the Model/World Space option of Noise, Cells and Gradient ([c81a96a](https://github.com/mzak-dev/Rustium/commit/c81a96aa6f4c4dd43a5edeab1cbb5664987694f3))
- **core:** lay samples out left to right, list outputs under Surface and label frame and duplicate edits ([3b69125](https://github.com/mzak-dev/Rustium/commit/3b69125983f627e6e097ca132d37c3a38be04330))
- **render:** walk the glass dither threshold along a golden-ratio sequence so it averages out ([affb820](https://github.com/mzak-dev/Rustium/commit/affb820086ae6ebf9ccd14ff6526bedd751ec240))
- **app:** keep the typed text of the Model name field until editing ends ([443288d](https://github.com/mzak-dev/Rustium/commit/443288dd80efa1e36009d5b7fb575c5e4b51a029))
- **app:** polish the Effects node editor against the mock-up ([9f9f709](https://github.com/mzak-dev/Rustium/commit/9f9f70947b9b2ab4e496b96b3abc810ab9203c4e))
- **render:** shade view passes through the local-position material call ([f86fcfc](https://github.com/mzak-dev/Rustium/commit/f86fcfc68277414fb3609242ac6e875c685483e6))
- **app:** close the Palette popover and the assign grid on Escape without stepping out ([2a457af](https://github.com/mzak-dev/Rustium/commit/2a457af4c726e8ead804d7d9d4e84cf0401f3433))
- **render:** keep the interactive preview coherent while the view changes ([3055097](https://github.com/mzak-dev/Rustium/commit/3055097a0dd208429991fc13bb06f4c49b9c206e))
- **app:** keep an offered untitled recovery file when the prompt is dismissed ([ab34315](https://github.com/mzak-dev/Rustium/commit/ab34315e1b08c988fc75b60bf31fcb95ac35ba64))
- **render:** evaluate haze shadow density at the World position ([3d47f8a](https://github.com/mzak-dev/Rustium/commit/3d47f8a11fb1aed6f555e7150b0fee85f74d12ba))
- **app:** drop a rolled-back node duplicate from History and Redo ([079ba11](https://github.com/mzak-dev/Rustium/commit/079ba11b7e610697ae7e5350a6009ec3dd700790))
- **app:** keep the queue on the live view when the default Shot is renamed ([24c719b](https://github.com/mzak-dev/Rustium/commit/24c719b0aea51489e488a4762802b988fe7bb2fa))
- **app:** tag failed saves with their document and keep Save during a running save ([02d6a61](https://github.com/mzak-dev/Rustium/commit/02d6a6181e34615880db8bf4e70e63b521af7109))
- **app:** index the hotbar slot defensively and handle maximize double clicks ([ddf8db0](https://github.com/mzak-dev/Rustium/commit/ddf8db010ee7e6a602a006d17441184d660be837))
- **app:** close Effects Escape ownership with the Material tab and remember island widths ([6e04303](https://github.com/mzak-dev/Rustium/commit/6e04303a4ede13156eb5476b1aa33d0ae18c5df8))
- **app:** open the tool wheel on a slow right click ([bf44105](https://github.com/mzak-dev/Rustium/commit/bf441053fbbbe879a29f99584b0f1fe38ac06be5))
- **app:** a click that leaves a text field does not run the active Tool ([3ff1e94](https://github.com/mzak-dev/Rustium/commit/3ff1e944e7825dc98df7978b067bbae0f4817952))
- **render:** let the material buffers be copied for offline render snapshots ([7153765](https://github.com/mzak-dev/Rustium/commit/71537651ab0a26a5e2113b15656eb253ac32aa1e))
- **render:** follow Model space through a linked Position, keep opaque shadows, cut TAA on view change ([e93975c](https://github.com/mzak-dev/Rustium/commit/e93975cdc00ecda87b741a48808f605661370fb2))
- **app:** Effects editor polish (localized copies and frames, hotbar and hints fit, picker, node params, History names) ([ee1fda4](https://github.com/mzak-dev/Rustium/commit/ee1fda45867d49ac35e92bdcf6160ab5b760f6c3))
- **app:** send letters typed in the same frame as Tab to the node search ([cc30d96](https://github.com/mzak-dev/Rustium/commit/cc30d9635afdc191a910df1499031039654809e8))
- **render:** list graphics devices and decide the startup fallback to Automatic ([fa2caf0](https://github.com/mzak-dev/Rustium/commit/fa2caf0d20685698294d5882d24a4ff1775fe41d))
- **app:** match the start screen layout and show the content summary for saved files ([efef95b](https://github.com/mzak-dev/Rustium/commit/efef95bbcaf5f12bfb2104d6af744c80444ff3ca))
- **app:** end long Node names with an ellipsis and show them in a tooltip ([0c6d4fd](https://github.com/mzak-dev/Rustium/commit/0c6d4fd157712ecfadf44f7db00ff893bf1202f1))
- **app:** never fail to start on a missing graphics backend, and polish Settings and HUD layout ([eac9680](https://github.com/mzak-dev/Rustium/commit/eac9680644b480b49ad268c90f09310acbd6d6e6))
- **render:** accumulate the view passes beside the beauty image so switching them never restarts ([f997039](https://github.com/mzak-dev/Rustium/commit/f997039640d29fc71034622b281a5c590adb2b05))
- **render:** let sunlight through glass in shadow rays, dimmed by transmission and tinted by its color ([36f3f2b](https://github.com/mzak-dev/Rustium/commit/36f3f2b3a622f47ad6413e31d274dfdc7a414e63))
- **render:** denoise through depth of field and clamp fireflies from the lens ([6a24304](https://github.com/mzak-dev/Rustium/commit/6a24304e53c9d6c8c7b7bab4206ade9bf0f671ca))
- **app:** centre bottom islands from their remembered width so they do not jump when the content changes ([47b3e59](https://github.com/mzak-dev/Rustium/commit/47b3e59e8e2f35bc9c19f2c5df8cb50b07012e66))
- **app:** validate the output size live, keep Shot icons and names, and tidy Render output and readout ([72f1e75](https://github.com/mzak-dev/Rustium/commit/72f1e7540fca1df8b73db0f0a55bf5fb82d0d1d4))
- **render:** turn DirectX 12 off until the path tracer compiles there, and show it greyed out with a WIP hint ([175d766](https://github.com/mzak-dev/Rustium/commit/175d76677e1243a161a18589fab67c385cc4ea01))
- **core:** shrink the Volume on erase, dig brush cubes in from the face, skip the voxel a ray starts in ([7d87093](https://github.com/mzak-dev/Rustium/commit/7d87093eb6c0112b83028ae0ec9f3b39bd21ea99))
- **app:** aim strokes at the Model as it was at the press and fill the way between frames ([bec727f](https://github.com/mzak-dev/Rustium/commit/bec727fd63fe114b3b150ba7ad9fe09609e0d0d9))
- **app:** list graphics devices before opening the window's GPU ([05ee991](https://github.com/mzak-dev/Rustium/commit/05ee9912752a25ddaffdca6b4941050d261de610))
- **core:** build an empty Model on the floor, using upright planes only for a view from the side ([432fcb0](https://github.com/mzak-dev/Rustium/commit/432fcb0f1ee6bee624ab5b2ea8b6a9c4eec6b18c))

### Performance

- **core:** binary greedy chunk meshing ([2c60d0c](https://github.com/mzak-dev/Rustium/commit/2c60d0c416a5b9ef9a2fbf5ba77913555f598485))
