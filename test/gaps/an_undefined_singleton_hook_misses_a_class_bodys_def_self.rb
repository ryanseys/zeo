# `def self.x` calls `singleton_method_added`, so it raises once that name is
# undefined. zeo installs a class body's `def self.x` before the program runs
# and finds no hook to call.
class K
  class << self; undef_method :singleton_method_added; end
end
begin
  class K; def self.foo; end; end
rescue NoMethodError
  puts $!.message
end
__END__
undefined method 'singleton_method_added' for class K
