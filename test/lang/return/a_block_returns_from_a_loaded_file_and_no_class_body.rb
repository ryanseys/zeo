# A `return` in a block at the level of a loaded file ends that file. In a class
# body there is nothing for it to end.

require "tempfile"
def run(source)
  Tempfile.create(["part", ".rb"]) do |file|
    file.write(source)
    file.flush
    p load(file.path)
  end
rescue LocalJumpError => e
  p e.class, e.message
end
run "puts 1\nproc { return }.call\nputs 2\n"
run "puts 1\n[1].each { |x| return x }\nputs 2\n"
run "class K; puts 1; 1.times { return }; puts 2; end"
run "def m = [1].each { return 5 }\np m\n->{ return 3 }.call\nputs 2"
def outer(source) = [1].each { run(source); return :outer }
p outer("proc { return 5 }.call")
class KK; puts 1; begin; 1.times { return }; rescue LocalJumpError => e; p e; end; puts 2; end
__END__
1
true
1
true
1
LocalJumpError
"unexpected return"
5
2
true
true
:outer
1
#<LocalJumpError: unexpected return>
2
