# Process.daemon goes on in a child that leads a session of its own. It works
# from "/" with its standard streams on /dev/null unless told to keep them.
require "tmpdir"

def daemon_says(*args)
  Dir.mktmpdir do |dir|
    out = File.join(dir, "said")
    before = Process.pid
    pid = fork do
      Dir.chdir(dir)
      answer = Process.daemon(*args)
      puts "lost" unless args[1]
      File.write("#{out}.part", [
        answer,
        Process.pid == before,
        Process.getsid(0) == Process.pid,
        Dir.pwd == "/",
        File.identical?("/dev/stdout", "/dev/null"),
      ].inspect)
      File.rename("#{out}.part", out)
      exit!
    end
    Process.wait(pid)
    p $?.success?
    sleep 0.01 until File.exist?(out)
    puts File.read(out)
  end
end

daemon_says
daemon_says(true)
daemon_says(true, true)
daemon_says(nil, true)
__END__
true
[0, false, true, true, true]
true
[0, false, true, false, true]
true
[0, false, true, false, false]
true
[0, false, true, true, false]
