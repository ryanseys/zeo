# `def self.x` in a reopened builtin replaces the built-in class method from
# that line on, and `super` still reaches nothing where the module has no
# ancestor to answer.
def root = Math.sqrt(4)
p root, Math.singleton_methods(false).include?(:sqrt)
module Math; def self.sqrt(x) = [:mine, x]; end
p root, Math.sqrt(9)

p File.basename("a/b")
class File; def self.basename(path) = [:mine, super]; end
begin
  p File.basename("a/b")
rescue NoMethodError => e
  puts e.message
end

p Process.pid.class, Process.respond_to?(:zork)
module Process
  def self.zork = 1
  def self.pid = "mine"
end
p Process.zork, Process.pid

$stderr = $stdout
warn "before the hook"
module Warning; def self.warn(message, **) = print("hook: ", message); end
warn "after the hook"
__END__
2.0
true
[:mine, 4]
[:mine, 9]
"b"
super: no superclass method 'basename' for class File
Integer
false
1
"mine"
before the hook
hook: after the hook
