# The commands, modes and options of `IO.popen`.
def t
  p yield
rescue Exception => e
  puts "#{e.class}: #{e.message}"
end

t { IO.popen("echo hi", "r:ascii") { |f| [f.external_encoding, f.read] } }
t { IO.popen(["echo", "hi"], mode: "r", external_encoding: "ascii", err: :out) { |f| f.read.encoding } }
t { IO.popen("echo hi", "r", "w") }
t { IO.popen("echo hi", "zz") }
t { IO.popen({ "A" => "b" }, "echo $A", &:read) }
t { IO.popen([{ "A" => "b" }, "sh", "-c", "echo $A >&2", { err: %i[child out] }], "r", internal_encoding: "euc-jp") { |f| [f.read, f.internal_encoding] } }
t { IO.popen([%w[sh zzz], "-c", "echo $0"], &:read) }
t { IO.popen("cat", "r+") { |f| f.puts "a"; f.close_write; [f.read, f.closed?] } }
t { IO.popen("cat", "r+") { |f| f.close_read; f.closed? } }
t { IO.popen("cat >/dev/null", "w") { |f| f.close_write; f.closed? } }
t { IO.popen("-") { |f| f ? f.read : puts("child") } }
t { IO.popen("-", "r+") { |f| f ? (f.puts "x"; f.gets) : puts("child #{gets}") } }
t { IO.popen("exit 3") {}; $?.exitstatus }
t { IO.popen("nonexist_zz") }
t { IO.popen([]) }
t { IO.popen(3) }
# A Hash that is no keyword is still the options.
t { IO.popen("echo out; echo err >&2", { err: %i[child out] }, &:read) }
t { IO.popen("echo hi", "r", { external_encoding: "ascii" }) { |f| f.read.encoding } }
t { IO.popen({ "A" => "b" }, "echo $A", {}, &:read) }

__END__
[#<Encoding:US-ASCII>, "hi\n"]
#<Encoding:US-ASCII>
ArgumentError: wrong number of arguments (given 3, expected 1..2)
ArgumentError: invalid access mode zz
"b\n"
["b\n", #<Encoding:EUC-JP>]
"zzz\n"
["a\n", false]
false
true
"child\n"
"child x\n"
3
Errno::ENOENT: No such file or directory - nonexist_zz
ArgumentError: wrong number of arguments (given 0, expected 1+)
TypeError: no implicit conversion of Integer into String
"out\nerr\n"
#<Encoding:US-ASCII>
"b\n"
