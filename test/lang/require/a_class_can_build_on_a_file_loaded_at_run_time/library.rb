module Library
  class Base
    def self.inherited(subclass) = p([:inherited, subclass])
    def base = :base
  end

  module Mixed
    def self.included(base) = p([:included, base])
    def mixed = :mixed
  end

  module Extending
    def self.extended(base) = p([:extended, base])
    def extending = :extending
  end
end
