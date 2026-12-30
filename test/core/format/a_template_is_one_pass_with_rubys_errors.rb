# Every check sprintf.c makes on a template, in the order it makes them: a
# template with two mistakes reports the one ruby meets first.

def try(template, *args)
  p format(template, *args)
rescue => e
  puts "#{template.inspect}: #{e.class}: #{e.message}"
end

try "100%"
try "%", 1
try "%-", 1
try "%5", 1
try "%y", 1
try "%\n", 1
try "%.", 1
try "%5-d", 1
try "%.2 d", 1
try "%5 5d", 1
try "%.2*d", 1, 2
try "%.1.2f", 1
try "%99999999999d", 1
try "%.99999999999d", 1
try "%-%"
try "%1$1$d", 1
try "%0$d", 1
try "%1$d %d", 1
try "%d %1$d", 1
try "%d %<a>d", 1
try "%1$d %<a>d", 1
try "%<a>d %d", { a: 1 }
try "%<a>d %1$d", { a: 1 }
try "%<a><b>d", { a: 1, b: 2 }
try "%<a", { a: 1 }
try "%<a>d", 1
try "%<a>d", { a: 1 }, 2
try "%{b}", { a: 1 }
try "%d %d", 1
try "%y %d"
try "%c", -1
try "%*d", 2**40, 1
try "%d", "12x"
try "%d", Float::NAN
try "%f", nil

begin
  format("%<b>d", { a: 1 })
rescue KeyError => e
  p e.key, e.receiver
end
p format("%<b>d %{c}", Hash.new { |_, key| key == :b ? 7 : "default" })
p "%d" % Class.new { def to_ary = [9] }.new
p format("%5{a}|%-5{a}|", a: 1)
p format("%2$*1$d|%.*f", 5, 6) rescue p $!.message
p format("%2$*1$d|", 5, 6)
p format("%.*f|%-*d|", 2, 1.239, 4, 7)

$VERBOSE = true
$stderr = $stdout
p format("%d", 1, 2)
p format("%d", 1, 2) { }
p format("none", { a: 1 })
__END__
"100%": ArgumentError: incomplete format specifier; use %% (double %) instead
"%": ArgumentError: incomplete format specifier; use %% (double %) instead
"%-": ArgumentError: malformed format string
"%5": ArgumentError: malformed format string - %*[0-9]
"%y": ArgumentError: malformed format string - %y
"%\n": ArgumentError: malformed format string
"%.": ArgumentError: malformed format string - %*[0-9]
"%5-d": ArgumentError: flag after width
"%.2 d": ArgumentError: flag after precision
"%5 5d": ArgumentError: flag after width
"%.2*d": ArgumentError: width after precision
"%.1.2f": ArgumentError: precision given twice
"%99999999999d": ArgumentError: width too big
"%.99999999999d": ArgumentError: precision too big
"%-%": ArgumentError: invalid format character - %
"%1$1$d": ArgumentError: value given twice - 1$
"%0$d": ArgumentError: malformed format string - %$
"%1$d %d": ArgumentError: unnumbered(1) mixed with numbered
"%d %1$d": ArgumentError: numbered(1) after unnumbered(1)
"%d %<a>d": ArgumentError: named<a> after unnumbered(1)
"%1$d %<a>d": ArgumentError: named<a> after numbered
"%<a>d %d": ArgumentError: unnumbered(1) mixed with named
"%<a>d %1$d": ArgumentError: numbered(1) after named
"%<a><b>d": ArgumentError: named<b> after <a>
"%<a": ArgumentError: malformed name - unmatched parenthesis
"%<a>d": ArgumentError: one hash required
"%<a>d": ArgumentError: one hash required
"%{b}": KeyError: key{b} not found
"%d %d": ArgumentError: too few arguments
"%y %d": ArgumentError: malformed format string - %y
"%c": ArgumentError: invalid character
"%*d": RangeError: integer 1099511627776 too big to convert to 'int'
"%d": ArgumentError: invalid value for Integer(): "12x"
"%d": FloatDomainError: NaN
"%f": TypeError: can't convert nil into Float
:b
{a: 1}
"7 default"
"9"
"    1|1    |"
"unnumbered(1) mixed with numbered"
"    6|"
"1.24|7   |"
core/format/a_template_is_one_pass_with_rubys_errors.rb:60: warning: too many arguments for format string
"1"
core/format/a_template_is_one_pass_with_rubys_errors.rb:61: warning: too many arguments for format string
"1"
"none"
