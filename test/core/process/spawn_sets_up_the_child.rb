# The rest of spawn's options and its argument forms: the environment, the
# directory, umask, limits, process groups, [name, argv0], and what goes
# through a shell.
def run(*args)
  r, w = IO.pipe
  options = args.last.is_a?(Hash) && args.size > 1 ? args.pop : {}
  pid = spawn(*args, out: w, **options)
  w.close
  Process.wait(pid)
  r.read
end

ENV["KEPT"] = "kept"
p run({ "ADDED" => "a b", "KEPT" => nil }, "echo $ADDED-$KEPT-")
p run({ "ADDED" => "1" }, "/usr/bin/env", unsetenv_others: true)
p run("pwd", chdir: "/")
p run("umask;", umask: 0o27)
p run("ulimit -n; ulimit -Hn", rlimit_nofile: [64, 128])
p run("ulimit -c;", rlimit_core: 0)
p run(["/bin/sh", "renamed"], "-c", "echo $0")
p run(["echo", "echo"])
p run("echo", "$HOME", "*")
p run("echo   split    words")
p run("exit 3; echo no"), $?.exitstatus
p run("A=1 env | grep ^A=")

leader = spawn("sleep 5", pgroup: true)
p Process.getpgid(leader) == leader
member = spawn("sleep 5", pgroup: leader)
p Process.getpgid(member) == leader
Process.kill(:TERM, -leader)
Process.wait(leader); Process.wait(member)
p $?.termsig

to_hash = Object.new
def to_hash.to_hash = { "FROM" => "to_hash" }
p run(to_hash, "echo $FROM")

[["no_such_program"], [""], ["a\0b"], [{ "A=B" => "1" }, "true"], [{ "A" => "x\0" }, "true"],
 [["one"]], [[1, 2]], [nil], [], ["true", { chdir: "/no/such" }], ["/"]].each do |args|
  spawn(*args)
  puts "accepted #{args}"
rescue ArgumentError, TypeError, SystemCallError => e
  puts "#{e.class}: #{e.message}"
end
p $?.exitstatus

p system("exit 3"), $?.exitstatus, system("no_such_program"), $?.exitstatus
begin
  system("exit 3", exception: true)
rescue RuntimeError => e
  puts e.message
end
begin
  system("no_such_program", exception: true)
rescue SystemCallError => e
  puts e.message
end
begin
  exec("true", chdir: "/no/such")
rescue SystemCallError => e
  puts e.message
end
p IO.popen({ "X" => "popen" }, ["sh", "-c", "echo $X; cat"], "r+", err: :out) { |io| io.puts "in"; io.close_write; io.read }
__END__
"a b--\n"
"ADDED=1\n"
"/\n"
"0027\n"
"64\n128\n"
"0\n"
"renamed\n"
"\n"
"$HOME *\n"
"split words\n"
""
3
"A=1\n"
true
true
15
"to_hash\n"
Errno::ENOENT: No such file or directory - no_such_program
Errno::ENOENT: No such file or directory - 
ArgumentError: string contains null byte
ArgumentError: environment name contains a equal : A=B
ArgumentError: string contains null byte
ArgumentError: wrong first argument
TypeError: no implicit conversion of Integer into String
TypeError: no implicit conversion of nil into String
ArgumentError: wrong number of arguments (given 0, expected 1+)
Errno::ENOENT: No such file or directory - /no/such
Errno::EACCES: Permission denied - /
127
false
3
nil
127
Command failed with exit 3: exit 3
No such file or directory - no_such_program
No such file or directory - /no/such
"popen\nin\n"
