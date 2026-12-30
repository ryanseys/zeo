# A lockfile that lists a default gem, against a store that holds it, must not
# swap a working library for a C extension zeo cannot run. `strscan` alone
# stopped every project whose lockfile reached it.
#@ zeo: --gem-path ../vendor/gems --bundle-gemfile ../Gemfile
require "strscan"
require "stringio"
require "date"
require "digest"
require "zlib"
require "bigdecimal"
require "yaml"

s = StringScanner.new("3.14 abc")
p s.scan(/\d+/), s.scan(/\./), s.scan_until(/(?<word>[a-z]+)/), s[:word], s.eos?
p StringIO.new("one\ntwo\n").gets
p (Date.new(2026, 1, 31) >> 1).strftime("%F %a")
p Digest::SHA256.hexdigest("zeo")[0, 16]
p Zlib::Inflate.inflate(Zlib::Deflate.deflate("zeo" * 20)).size
p BigDecimal("0.1") + BigDecimal("0.2") == BigDecimal("0.3")
p YAML.load("a: [1, 2]")
__END__
"3"
"."
"14 abc"
"abc"
true
"one\n"
"2026-02-28 Sat"
"3d6780af3250f8de"
60
true
{"a" => [1, 2]}
