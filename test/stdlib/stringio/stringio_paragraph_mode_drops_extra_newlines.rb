# A paragraph ends with two newlines, however many follow it. stringio 3.2.3
# changed this: up to 3.2.0 the extra newlines stayed on the paragraph.
require "stringio"

TEXT = "one\n\n\n\ntwo\nstill two\n\nthree\n"

p StringIO.new(TEXT).each_line("").to_a
p StringIO.new(TEXT).each_line("", chomp: true).to_a

io = StringIO.new(TEXT)
p [io.gets(""), io.pos, io.lineno]
p [io.gets(""), io.pos, io.lineno]
p [io.gets(nil), io.pos, io.lineno]
p io.gets("")

p StringIO.new("\n\n\nafter\n\n\n").each_line("").to_a
__END__
["one\n\n", "two\nstill two\n\n", "three\n"]
["one", "two\nstill two", "three\n"]
["one\n\n", 7, 1]
["two\nstill two\n\n", 22, 2]
["three\n", 28, 3]
nil
["after\n\n"]
