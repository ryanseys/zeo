# `protected` inside `class << self` marks the class method, and a call from
# outside raises. zeo's class-method table records private or not, nothing else.
class C
  class << self
    protected def m = 1
    def call_it = self.m
  end
end
p C.call_it
begin; C.m; rescue NoMethodError; puts $!.message; end
p C.respond_to?(:m)
__END__
1
protected method 'm' called for class C
false
