# Every group of core methods ruby calls one method, and every name it reports
# as an alias of another. `core_aliases.rs` is written from this answer.
mods = []
# What RubyGems, Bundler and the gems they load bring along is not core.
NOT_CORE = %i[Gem Bundler Monitor MonitorMixin DidYouMean ErrorHighlight SyntaxSuggest RubyVM Buffer Ruby Zeo]
def walk(m, mods)
  m.constants(false).each do |c|
    next if m.autoload?(c) || NOT_CORE.include?(c)
    v = m.const_get(c) rescue next
    next if !(Module === v) || mods.include?(v)
    mods << v
    walk(v, mods)
  end
end
walk(Object, mods)
mods.sort_by(&:name).each do |c|
  # Its rows are whatever the platform lacks, and `Tms` inherits its aliases.
  next if c == Process::Sys || c == Process::Tms || c == SignalException

  [[c, ""], [c.singleton_class, "."]].each do |k, s|
    ms = (k.instance_methods(false) + k.private_instance_methods(false)).sort - %i[gem_original_require no_warning_require]
    um = ms.to_h { |n| [n, (k.instance_method(n) rescue nil)] }.compact
    ms = um.keys
    seen = []
    ms.each do |n|
      g = ms.select { |x| um[n] == um[x] }
      next if g.size < 2 || seen.include?(g)
      seen << g
      puts "same #{c.name}#{s} #{g.join(' ')}"
      hashes = g.map { |x| um[x].hash }.uniq.size
      puts "UNEQUAL HASHES" if hashes != 1 && c != Kernel
    end
    ms.each { |n| o = um[n].original_name; puts "alias #{c.name}#{s} #{n} <- #{o}" if o != n }
  end
end
__END__
same Array [] slice
same Array append push
same Array collect map
same Array collect! map!
same Array detect find
same Array filter select
same Array filter! select!
same Array find_index index
same Array initialize_copy replace
same Array inspect to_s
same Array length size
same Array prepend unshift
alias Array append <- push
alias Array prepend <- unshift
alias Array to_s <- inspect
same BasicObject == equal?
same BasicObject singleton_method_added singleton_method_removed singleton_method_undefined
same Complex / quo
same Complex abs magnitude
same Complex angle arg phase
same Complex conj conjugate
same Complex imag imaginary
same Complex rect rectangular
same Complex. rect rectangular
same Data inspect to_s
alias Data to_s <- inspect
same Dir path to_path
same Dir pos tell
same Dir. delete rmdir unlink
same Dir. getwd pwd
alias Dir. delete <- rmdir
alias Dir. unlink <- rmdir
same Encoding name to_s
alias Encoding to_s <- name
same Enumerable collect map
same Enumerable collect_concat flat_map
same Enumerable detect find
same Enumerable entries to_a
same Enumerable filter find_all select
same Enumerable include? member?
same Enumerable inject reduce
same Enumerator each_with_object with_object
same Enumerator::ArithmeticSequence == === eql?
same Enumerator::Lazy _enumerable_collect _enumerable_map
same Enumerator::Lazy _enumerable_collect_concat _enumerable_flat_map
same Enumerator::Lazy _enumerable_filter _enumerable_find_all _enumerable_select
same Enumerator::Lazy chunk chunk_while slice_after slice_before slice_when
same Enumerator::Lazy collect map
same Enumerator::Lazy collect_concat flat_map
same Enumerator::Lazy enum_for to_enum
same Enumerator::Lazy filter find_all select
alias Enumerator::Lazy _enumerable_collect <- collect
alias Enumerator::Lazy _enumerable_collect_concat <- collect_concat
alias Enumerator::Lazy _enumerable_drop <- drop
alias Enumerator::Lazy _enumerable_drop_while <- drop_while
alias Enumerator::Lazy _enumerable_each_with_index <- each_with_index
alias Enumerator::Lazy _enumerable_filter <- filter
alias Enumerator::Lazy _enumerable_filter_map <- filter_map
alias Enumerator::Lazy _enumerable_find_all <- find_all
alias Enumerator::Lazy _enumerable_flat_map <- flat_map
alias Enumerator::Lazy _enumerable_grep <- grep
alias Enumerator::Lazy _enumerable_grep_v <- grep_v
alias Enumerator::Lazy _enumerable_map <- map
alias Enumerator::Lazy _enumerable_reject <- reject
alias Enumerator::Lazy _enumerable_select <- select
alias Enumerator::Lazy _enumerable_take <- take
alias Enumerator::Lazy _enumerable_take_while <- take_while
alias Enumerator::Lazy _enumerable_uniq <- uniq
alias Enumerator::Lazy _enumerable_with_index <- with_index
alias Enumerator::Lazy _enumerable_zip <- zip
alias Enumerator::Lazy force <- to_a
same FalseClass ^ |
same FalseClass inspect to_s
alias FalseClass inspect <- to_s
same Fiber inspect to_s
alias Fiber inspect <- to_s
same File. delete unlink
same File. empty? zero?
same File. fnmatch fnmatch?
same FileTest empty? zero?
same FileTest. empty? zero?
same Float % modulo
same Float == ===
same Float abs magnitude
same Float angle arg phase
same Float fdiv quo
same Float inspect to_s
same Float to_i to_int
alias Float inspect <- to_s
alias Float magnitude <- abs
same Hash []= store
same Hash each each_pair
same Hash filter select
same Hash filter! select!
same Hash has_key? include? key? member?
same Hash has_value? value?
same Hash initialize_copy replace
same Hash inspect to_s
same Hash length size
same Hash merge! update
alias Hash to_s <- inspect
same IO each each_line
same IO eof eof?
same IO fileno to_i
same IO isatty tty?
same IO path to_path
same IO pos tell
alias IO to_i <- fileno
same Integer % modulo
same Integer == ===
same Integer abs magnitude
same Integer inspect to_s
same Integer next succ
alias Integer inspect <- to_s
alias Integer magnitude <- abs
same Kernel enum_for to_enum
same Kernel fail raise
same Kernel format sprintf
same Kernel is_a? kind_of?
same Kernel then yield_self
alias Kernel yield_self <- then
same Kernel. fail raise
same Kernel. format sprintf
same Marshal. load restore
alias Marshal. restore <- load
same MatchData == eql?
same MatchData captures deconstruct
same MatchData length size
alias MatchData deconstruct <- captures
same Method == eql?
same Method === [] call
same Method inspect to_s
same Module class_eval module_eval
same Module class_exec module_exec
same Module const_added extended included method_added method_removed method_undefined prepended
same Module inspect to_s
alias Module inspect <- to_s
same NilClass ^ |
same Numeric % modulo
same Numeric abs magnitude
same Numeric angle arg phase
same Numeric conj conjugate
same Numeric imag imaginary
same Numeric rect rectangular
alias Numeric conj <- conjugate
alias Numeric imag <- imaginary
same ObjectSpace::WeakMap each each_pair
same ObjectSpace::WeakMap include? key? member?
same ObjectSpace::WeakMap length size
same Pathname + /
same Pathname == === eql?
same Pathname delete unlink
same Pathname to_path to_s
alias Pathname / <- +
alias Pathname === <- ==
alias Pathname delete <- unlink
alias Pathname eql? <- ==
alias Pathname to_path <- to_s
same Pathname. getwd pwd
alias Pathname. pwd <- getwd
same Proc == eql?
same Proc === [] call yield
same Proc inspect to_s
alias Proc inspect <- to_s
same Process wait waitpid
same Process wait2 waitpid2
same Process. wait waitpid
same Process. wait2 waitpid2
same Process::GID. eid= grant_privilege
alias Process::GID. eid= <- grant_privilege
same Process::UID. eid= grant_privilege
alias Process::UID. eid= <- grant_privilege
same Ractor << send
same Ractor inspect to_s
same Ractor receive recv
alias Ractor << <- send
alias Ractor recv <- receive
alias Ractor to_s <- inspect
same Ractor. receive recv
alias Ractor. recv <- receive
same Ractor::MovedObject ! != == __id__ __send__ equal? instance_eval instance_exec method_missing
same Ractor::Port << send
alias Ractor::Port << <- send
same Random::Formatter rand random_number
same Range entries to_a
same Range include? member?
same Rational / quo
same Rational abs magnitude
same Regexp == eql?
same Regexp. escape quote
same Set & intersection
same Set + union |
same Set - difference
same Set < proper_subset?
same Set << add
same Set <= subset?
same Set == eql?
same Set === include? member?
same Set > proper_superset?
same Set >= superset?
same Set collect! map!
same Set filter! select!
same Set inspect to_s
same Set length size
alias Set + <- |
alias Set < <- proper_subset?
alias Set << <- add
alias Set <= <- subset?
alias Set === <- include?
alias Set > <- proper_superset?
alias Set >= <- superset?
alias Set difference <- -
alias Set eql? <- ==
alias Set filter! <- select!
alias Set intersection <- &
alias Set length <- size
alias Set map! <- collect!
alias Set member? <- include?
alias Set to_s <- inspect
alias Set union <- |
same String -@ dedup
same String == ===
same String [] slice
same String initialize_copy replace
same String intern to_sym
same String length size
same String next succ
same String next! succ!
same String to_s to_str
alias String dedup <- -@
same Struct deconstruct to_a values
same Struct filter select
same Struct inspect to_s
same Struct length size
alias Struct to_s <- inspect
same Symbol == ===
same Symbol [] slice
same Symbol id2name name to_s
same Symbol intern to_sym
same Symbol length size
same Symbol next succ
alias Symbol id2name <- to_s
alias Symbol intern <- to_sym
alias Symbol name <- to_s
same Thread exit kill terminate
same Thread inspect to_s
alias Thread inspect <- to_s
same Thread. fork start
same Thread::Queue << enq push
same Thread::Queue deq pop shift
same Thread::Queue length size
alias Thread::Queue << <- push
alias Thread::Queue deq <- pop
alias Thread::Queue enq <- push
alias Thread::Queue shift <- pop
alias Thread::Queue size <- length
same Thread::SizedQueue << enq push
same Thread::SizedQueue deq pop shift
alias Thread::SizedQueue << <- push
alias Thread::SizedQueue deq <- pop
alias Thread::SizedQueue enq <- push
alias Thread::SizedQueue shift <- pop
same Time asctime ctime
same Time day mday
same Time dst? isdst
same Time getgm getutc
same Time gmt? utc?
same Time gmt_offset gmtoff utc_offset
same Time gmtime utc
same Time iso8601 xmlschema
same Time mon month
same Time nsec tv_nsec
same Time to_i tv_sec
same Time tv_usec usec
alias Time iso8601 <- xmlschema
same Time. gm utc
same Time. local mktime
alias Time. gm <- utc
alias Time. mktime <- local
same TrueClass inspect to_s
alias TrueClass inspect <- to_s
same UnboundMethod == eql?
same UnboundMethod inspect to_s
