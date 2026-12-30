# A library nothing required owns no name, so evaluated code may use it.
eval "class Digest; def hi = 1; end; p Digest.new.hi, Digest.class"
eval "module JSON; X = 1; end; p JSON::X, JSON.respond_to?(:parse)"
eval "Socket = 3; p Socket"
p Object.const_defined?(:Zlib), Object.constants.include?(:Zlib), defined?(Etc)
Zlib = 5
p Zlib
p Class.new(StandardError).name
begin; eval "Fcntl"; rescue NameError; puts $!.message; end
__END__
1
Class
1
false
3
false
false
nil
5
nil
uninitialized constant Fcntl
