# The gem idiom: one class name, two parents, and a guard on a constant the
# same module sets a few lines up. Only the half that runs defines anything.
module Pool
  JRUBY = false
  NATIVE = !JRUBY

  class Ruby
    def initialize(opts = {}) = p(opts)
  end
  class Java < Struct.new(:opts); end

  if JRUBY
    class Executor < Java; end
  else
    class Executor < Ruby
      IDLE = 60
    end
  end

  class Cached < Executor
    def initialize(opts = {})
      super({ idle: IDLE }.merge(opts))
    end
  end

  unless NATIVE
    class Timer < Java; end
  else
    class Timer < Ruby; end
  end
end
Pool::Cached.new(max: 7)
p Pool::Executor.superclass, Pool::Timer.superclass, Pool::Cached.ancestors.first(3)

# The same guard asked through a predicate the module extends itself with.
module Engine
  module Detect
    def jruby? = RUBY_ENGINE == "jruby"
  end
  extend Detect

  if Engine.jruby?
    class Impl < Array; end
  else
    class Impl < Hash; end
  end
end
p Engine::Impl.superclass
__END__
{idle: 60, max: 7}
Pool::Ruby
Pool::Ruby
[Pool::Cached, Pool::Executor, Pool::Ruby]
Hash
