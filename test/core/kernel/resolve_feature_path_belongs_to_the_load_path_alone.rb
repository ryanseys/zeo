# `$LOAD_PATH.resolve_feature_path` belongs to one array and to no other. Every
# way of asking about it agrees, including where a program gives `Array` a
# method of the same name.
class Array
  def resolve_feature_path(feature) = "array's own #{feature}"
end

def ask(array) = array.resolve_feature_path("no_such_lib_xyz")

# One call site meets an ordinary array first, then the load path, then an
# ordinary array again.
p ask([])
p ask($LOAD_PATH)
p ask([1])

p $LOAD_PATH.singleton_methods
p [].singleton_methods
p $LOAD_PATH.method(:resolve_feature_path).owner == Array
p [].method(:resolve_feature_path).owner == Array
p $LOAD_PATH.singleton_method(:resolve_feature_path).call("no_such_lib_xyz")
p $LOAD_PATH.public_send(:resolve_feature_path, "no_such_lib_xyz")

# `clone` keeps the singleton and `dup` drops it.
p $LOAD_PATH.clone.resolve_feature_path("no_such_lib_xyz")
p $LOAD_PATH.dup.resolve_feature_path("no_such_lib_xyz")

p $LOAD_PATH.singleton_class.instance_methods(false)
p $LOAD_PATH.singleton_class.method_defined?(:resolve_feature_path)
begin
  Marshal.dump($LOAD_PATH)
rescue TypeError => e
  puts e.message
end

# A row of the program's own on the same array still answers.
def $LOAD_PATH.first = :mine
p $LOAD_PATH.first
p [7].first
__END__
"array's own no_such_lib_xyz"
nil
"array's own no_such_lib_xyz"
[:resolve_feature_path]
[]
false
true
nil
nil
nil
"array's own no_such_lib_xyz"
[:resolve_feature_path]
true
singleton can't be dumped
:mine
7
