package release

import (
	"encoding/json"
	"strings"
	"tool/exec"
	"tool/file"
)

command: assemble: {
	directories: exec.Run & {
		cmd: ["mkdir", workDirectory + "/dist", workDirectory + "/metadata"]
	}
	targetList: file.Read & {
		filename: "packaging/homebrew-targets.json"
		contents: string
	}
	tdlibMarker: file.Read & {
		filename: workDirectory + "/tdlib-bottles"
		contents: string
	}
	_buildTDLib: ("true" | "false") & strings.TrimSpace(tdlibMarker.contents)
	_targets:    json.Unmarshal(targetList.contents)
	_formulae: [
		for target in _targets {{name: "gramwave", arch: target.arch}},
		for target in _targets if target.platform != _|_ && _buildTDLib == "true" {{name: "gramwave-tdlib", arch: target.arch}},
	]

	bottles: {
		for formula in _formulae {
			(formula.name + "-" + formula.arch): {
				_input: workDirectory + "/inputs/homebrew-" + formula.arch
				recipe: file.Glob & {
					glob:  _input + "/" + formula.name + "--*.bottle.json"
					files: [string]
				}
				read: file.Read & {
					filename: recipe.files[0]
					contents: string
				}
				_bottle: #Bottle & {
					formulaName: formula.name
					arch:        formula.arch
					metadata:    json.Unmarshal(read.contents)
				}
				_payload: _bottle.metadata["mag7ster/gramwave/"+formula.name].bottle.tags[formula.arch]
				verify: exec.Run & {
					cmd:   ["sha256sum", "--check"]
					dir:   _input
					stdin: "\(_payload.sha256)  \(_payload.filename)\n"
				}
				// A hard link stages without copying or replacing an existing asset.
				stage: exec.Run & {
					$after: [directories, verify]
					cmd:    ["ln", "--no-target-directory", "--", _input + "/" + _payload.filename, workDirectory + "/dist/" + _payload.filename]
				}
				storeMetadata: file.Create & {
					$after:   [directories, verify]
					filename: workDirectory + "/metadata/" + formula.name + "-" + formula.arch + ".json"
					contents: json.Marshal(_bottle.metadata)
				}
			}
		}
	}
	windows: {
		for arch in ["x64", "arm64"] {
			(arch): exec.Run & {
				$after: directories
				_name:  "gramwave-windows-" + arch + ".exe"
				cmd:    ["cp", "--", workDirectory + "/inputs/windows-" + arch + "/" + _name, workDirectory + "/dist/" + _name]
			}
		}
	}
}
