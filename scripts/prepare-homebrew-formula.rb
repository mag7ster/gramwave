path, newer, url, sha, version = ARGV
formula = File.read(path)
if newer == "false"
  url_line = /^  url "[^"]+"$/
  sha_line = /^  sha256 "[0-9a-f]{64}"$/
  abort "Expected one stable URL and checksum in #{path}" unless
    formula.scan(url_line).one? && formula.scan(sha_line).one?

  formula.sub!(url_line, "  url #{url.inspect}")
  formula.sub!(sha_line, "  sha256 #{sha.inspect}")
  version_line = "  version #{version.inspect}"
  if formula.match?(/^  version "[^"]+"$/)
    formula.sub!(/^  version "[^"]+"$/, version_line)
  else
    formula.sub!(url_line) { "#{Regexp.last_match(0)}\n#{version_line}" }
  end
end
formula.sub!(/^  bottle do\n.*?^  end\n/m, "")
File.write(path, formula)
