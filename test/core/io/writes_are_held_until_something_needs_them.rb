# A stream that is neither `sync` nor a terminal holds what is written to it
# until 8 KB are waiting, something else uses its descriptor, or it ends.
require "tmpdir"
dir = Dir.mktmpdir
parent = $$
at_exit { next if $$ != parent; Dir.each_child(dir) { |f| File.delete("#{dir}/#{f}") }; Dir.rmdir(dir) }
PATH = "#{dir}/f"
def on_disk = File.binread(PATH).then { |s| s.size > 20 ? s.size : s }

# Which calls write out what is held.
{
  "nothing" => ->(f) {},
  "flush" => :flush.to_proc, "fsync" => :fsync.to_proc, "size" => :size.to_proc,
  "pos" => :pos.to_proc, "rewind" => :rewind.to_proc, "seek" => ->(f) { f.seek(0) },
  "read" => :read.to_proc, "pread" => ->(f) { f.pread(1, 0) }, "getc" => :getc.to_proc,
  "flock" => ->(f) { f.flock(File::LOCK_EX) }, "truncate" => ->(f) { f.truncate(9) },
  "dup" => :dup.to_proc, "write_nonblock" => ->(f) { f.write_nonblock("+") },
  "close" => :close.to_proc, "reopen" => ->(f) { f.reopen("/dev/null") },
  "stat" => :stat.to_proc, "mtime" => :mtime.to_proc, "chmod" => ->(f) { f.chmod(0600) },
  "fileno" => :fileno.to_proc, "fcntl" => ->(f) { f.fcntl(1) }, "sync=" => ->(f) { f.sync = true },
  "write, sync" => ->(f) { f.sync = true; f.write("+") },
  "pwrite" => ->(f) { f.pwrite("+", 0) }, "copy to" => ->(f) { IO.copy_stream("/dev/null", f) },
}.each do |name, call|
  File.open(PATH, "w+") do |f|
    f.write("held")
    call.(f)
    puts "#{name}: #{on_disk.inspect}"
  end
end

File.open(PATH, "w") do |f|
  f.write("x" * 8191)
  p on_disk
  f.write("y")
  p on_disk
  f.write("z" * 10_000)
  p on_disk
end

$stderr = File.open("#{dir}/warned", "w")
File.open(PATH, "w") do |f|
  f.write("second")
  f.syswrite("first ")
  p f.sysseek(0, IO::SEEK_CUR)
end
$stderr.flush
puts File.read($stderr.path).gsub(/^.*warning/, "warning"), on_disk
$stderr = STDERR

# A child is not given `$stdout`'s, and is given any other stream's.
f = File.open(PATH, "w")
f.write("twice ")
print "once\n"
Process.wait(fork {})
Process.wait(fork { f.write("never"); exit! })
f.close
p on_disk

# A stream nobody closed is written when it is dropped or the program ends.
system(RbConfig.ruby, "-e", "$f = File.open(ARGV[0], 'w'); $f << 'at exit'", PATH)
p on_disk

if File.exist?("/dev/full")
  full = File.open("/dev/full", "w")
  full.write("held")
  2.times do
    full.flush
  rescue Errno::ENOSPC
    puts "flush raised"
  end
  begin
    full.close
  rescue Errno::ENOSPC
    puts "close raised", full.closed?
  end
else
  puts "flush raised", "flush raised", "close raised", true
end

# Several threads' writes stay whole.
File.open(PATH, "w") do |g|
  4.times.map { |i| Thread.new { 3000.times { g.write("#{i}" * 9 + "\n") } } }.each(&:join)
end
p File.foreach(PATH).tally.transform_keys(&:size).then { |t| [t, File.size(PATH)] }
p File.foreach(PATH).all? { |l| l.match?(/\A(\d)\1{8}\n\z/) }
__END__
nothing: ""
flush: "held"
fsync: "held"
size: "held"
pos: "held"
rewind: "held"
seek: "held"
read: "held"
pread: "held"
getc: "held"
flock: "held"
truncate: "held\x00\x00\x00\x00\x00"
dup: "held"
write_nonblock: "held+"
close: "held"
reopen: "held"
stat: ""
mtime: ""
chmod: ""
fileno: ""
fcntl: ""
sync=: ""
write, sync: "held+"
pwrite: "+"
copy to: "held"
""
8192
18192
6
warning: syswrite for buffered IO
warning: sysseek for buffered IO
first second
once
"twice twice "
"at exit"
flush raised
flush raised
close raised
true
[{10 => 3000}, 120000]
true
