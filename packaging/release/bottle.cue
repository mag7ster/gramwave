package release

import "strings"

releaseTag:    string             @tag(tag)
tapSnapshot:   =~"^[0-9a-f]{40}$" @tag(snapshot)
workDirectory: string             @tag(work)

#Bottle: {
	formulaName: "gramwave" | "gramwave-tdlib"
	arch:        string
	metadata: close({
		("mag7ster/gramwave/" + formulaName)!: {
			formula!: {
				path!:             "Library/Taps/mag7ster/homebrew-gramwave/Formula/" + formulaName + ".rb"
				tap_git_revision!: tapSnapshot
				...
			}
			bottle!: {
				root_url!: "https://github.com/mag7ster/gramwave/releases/download/" + releaseTag
				rebuild!:  0
				tags!: close({
					(arch)!: {
						filename!: strings.HasPrefix(formulaName+"-") & strings.HasSuffix("."+arch+".bottle.tar.gz") & =~"^[A-Za-z0-9._+-]+$"
						sha256!:   =~"^[0-9a-f]{64}$"
						...
					}
				})
				...
			}
			...
		}
	})
}
