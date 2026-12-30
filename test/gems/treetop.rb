# A grammar compiled at run time.
require "treetop"
Treetop.load_from_string(<<~G)
  grammar Letters
    rule a
      "x"+
    end
  end
G
p LettersParser.new.parse("xx").text_value
__END__
"xx"
