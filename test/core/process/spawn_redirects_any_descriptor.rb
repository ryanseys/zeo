# spawn's descriptor options: files by name, mode and permission, streams by
# name, number or IO, several at once, :close, and [:child, fd].
require "tmpdir"

Dir.mktmpdir do |dir|
  out = File.join(dir, "out")
  run = ->(*args) { Process.wait(spawn(*args)); $?.exitstatus }
  show = -> { puts File.read(out) }

  run.("echo one; echo two >&2", out: out, err: :out) rescue p $!
  run.("echo one; echo two >&2", [:out, :err] => out); show.()
  run.("echo more", 1 => [out, "a"]); show.()
  run.("echo a; echo b >&2", STDOUT => [out, "w", 0600], STDERR => [:child, :out]); show.()
  p File.stat(out).mode.to_s(8)
  run.("cat", in: out, out: out + "2"); p File.read(out + "2")
  run.("echo seven >&7", 7 => [out, File::WRONLY | File::TRUNC]); show.()

  r, w = IO.pipe
  run.("echo to the pipe", out: w); w.close; p r.read
  p run.("exec 2>&-; echo x >&3 2>/dev/null", 3 => :close) != 0

  as_io = Object.new
  as_io.define_singleton_method(:to_io) { @io ||= File.open(out, "w") }
  run.("echo through to_io", out: as_io); show.()

  # Only what an option names is inherited, unless the IO says otherwise.
  File.open(out) do |f|
    p run.("test -e /dev/fd/#{f.fileno}")
    f.close_on_exec = false
    p run.("test -e /dev/fd/#{f.fileno}")
    p run.("test -e /dev/fd/#{f.fileno}", close_others: true)
    f.close_on_exec = true
    p run.("test -e /dev/fd/#{f.fileno}", f => f)
  end

  [{ out: Object.new }, { out: :nowhere }, { nowhere: 1 }, { -1 => out },
   { out: [:child, :err] }, { 1 => out, :out => :err }, { out: "#{dir}/no/such" },
   { umask: "x" }, { pgroup: -1 }, { close_others: 1 }, { rlimit_cpu: [1, 2, 3] },
   { rlimit_nothing: 1 }, { exception: true }].each do |options|
    spawn("true", options)
    puts "#{options} was accepted"
  rescue ArgumentError, TypeError, SystemCallError => e
    puts "#{e.class}: #{e.message.gsub(dir, "DIR").gsub(/0x\h+/, "0x")}"
  end
end
__END__
two
one
two
one
two
more
a
b
"100644"
"a\nb\n"
seven
"to the pipe\n"
true
through to_io
1
0
1
0
ArgumentError: wrong exec redirect action
ArgumentError: wrong exec redirect symbol: nowhere
ArgumentError: wrong exec option symbol: nowhere
ArgumentError: negative file descriptor
ArgumentError: child fd 2 is not redirected
ArgumentError: fd 1 specified twice
Errno::ENOENT: No such file or directory - DIR/no/such
TypeError: no implicit conversion of String into Integer
ArgumentError: negative process group ID : -1
ArgumentError: expected true or false as close_others: 1
ArgumentError: wrong exec rlimit option
ArgumentError: wrong exec option symbol: rlimit_nothing
ArgumentError: exception option is not allowed
