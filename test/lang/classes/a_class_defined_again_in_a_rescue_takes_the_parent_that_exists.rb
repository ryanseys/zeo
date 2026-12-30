# `begin; class X < A; end; rescue; class X < B; end; end` gives X whichever
# parent exists when it runs. rspec picks the parent of one of its errors this
# way: Test::Unit's class where that library is loaded, StandardError where it
# is not. Here the file with the first parent is known but not loaded yet.

def load_unit
  require_relative "a_class_defined_again_in_a_rescue_takes_the_parent_that_exists/unit"
end

module Before
  begin
    class Fixed < Unit::Failed; end
  rescue NameError => e
    puts e.message
    class Fixed < StandardError
      def told = "own parent"
    end
  end
end
p Before::Fixed, Before::Fixed.superclass, Before::Fixed.new.told

load_unit

module After
  begin
    class Fixed < Unit::Failed; end
  rescue NameError
    class Fixed < StandardError; end
  end
end
p After::Fixed, After::Fixed.superclass

begin
  raise After::Fixed, "seen"
rescue Unit::Failed => e
  p e
end

__END__
uninitialized constant Before::Unit
Before::Fixed
StandardError
"own parent"
After::Fixed
Unit::Failed
#<After::Fixed: seen>
