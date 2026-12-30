puts "tagged.rb"
module Encoders
  module Tagged
    def self.included(base) = base.define_singleton_method(:tag) { :tagged }
    def mixed_in = true
  end
end
