// A second file of the same program, with a list of its own.
enum size { SMALL = 1, TALL = 300 };

int fits(enum size s)
{
    return s == TALL;
}
